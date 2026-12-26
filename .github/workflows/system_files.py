"""List a maker's newest release for an app whose files root puts in place.

Usage: system_files.py APP [--write] [--packages FOLDER]

APP is a recipe with `[system]`, such as 1password. The script reads the maker's
apt repository, checks its signature with the maker's key and each package with
the SHA-256 in the signed index, and lists the files the recipe takes from them.
It says what changed since the release CrowbarOS lists now. `--write` writes the
new list to `libs/crowbar-actions/system-files/APP.json`. `--packages` names a
folder that keeps the packages, to look into them or to run again without
fetching them. Nothing from a package is run or installed.

It needs gpg and gpgv.
"""
import argparse
from dataclasses import dataclass, field
from datetime import UTC, datetime
from email.utils import parsedate_to_datetime
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from harnesses import Refused, fetch

ROOT = Path(__file__).resolve().parents[2]
RECIPES = ROOT / 'libs/crowbar-actions/recipes'
RULES = ROOT / 'libs/crowbar-actions/system-files'
SIGNERS = {'1password': ('https://downloads.1password.com/linux/keys/1password.asc',
                         '3FEF9748469ADBE15DA7CA80AC2D62742012EA22')}
MACHINE = 'x86_64'
MOST_FILES = 256
MOST_PATH = 160
PLAIN = re.compile(r'(?!\.{1,2}(?:/|$))[A-Za-z0-9._+@%=,-]+(?:/(?!\.{1,2}(?:/|$))[A-Za-z0-9._+@%=,-]+)*')
NUMBERS = r'\d+(?:\.\d+)*'
VERSION = re.compile(rf'(?:(\d+):)?({NUMBERS})(?:-({NUMBERS}))?')


@dataclass(frozen=True)
class File:
    mode: str
    group: str
    sha256: str
    size: int


@dataclass(frozen=True)
class Package:
    name: str
    version: str
    path: str
    sha256: str
    size: int


@dataclass
class Contents:
    """What a release's packages hold. `aside` has the SHA-256 of what a person
    looks at when it changes: the packages' own scripts, and what is left out
    but for programs. `outside` has the mode of each file root puts nowhere."""
    files: dict = field(default_factory=dict)
    aside: dict = field(default_factory=dict)
    outside: dict = field(default_factory=dict)
    programs: set = field(default_factory=set)
    plain: set = field(default_factory=set)


def signed_text(message, key, fingerprint):
    """What the holder of the key signed, and nothing around it."""
    with tempfile.TemporaryDirectory() as folder:
        home = Path(folder)
        (home / 'key.asc').write_bytes(key)
        (home / 'message').write_bytes(message)
        run = ['--homedir', folder, '--batch', '--yes', '--output']
        opened = subprocess.run(['gpg', '--no-autostart', *run, home / 'key.gpg', '--dearmor', home / 'key.asc'],
                                capture_output=True, text=True)
        if opened.returncode:
            raise Refused(f"The maker's key is no key.\n{opened.stderr.strip()}")
        checked = subprocess.run(['gpgv', *run[:2], '--keyring', home / 'key.gpg', '--status-fd', '1', '--output',
                                  home / 'signed', home / 'message'], capture_output=True, text=True)
        said = [line.split()[1:] for line in checked.stdout.splitlines() if line.startswith('[GNUPG:] ')]
        signers = {words[-1] for words in said if words[0] == 'VALIDSIG'}
        if checked.returncode or signers != {fingerprint} or not any(words[0] == 'GOODSIG' for words in said):
            raise Refused(f'The index is not signed with the key {fingerprint}.\n{checked.stderr.strip()}')
        return (home / 'signed').read_text()


def held_to(data, sha256, size, what):
    if len(data) != size or hashlib.sha256(data).hexdigest() != sha256:
        raise Refused(f'{what} is not what the maker signed.')
    return data


def refuse_another_suite(said, suite):
    """The key can sign other suites too, and an index stays signed when it is old."""
    if suite not in (said.get('Suite'), said.get('Codename')):
        raise Refused(f'The index is of {repr(said["Suite"]) if "Suite" in said else "no suite"}, not of {suite!r}.')
    if until := said.get('Valid-Until'):
        try:
            is_past = parsedate_to_datetime(until).astimezone(UTC) < datetime.now(UTC)
        except ValueError:
            is_past = True
        if is_past:
            raise Refused(f'The index was good until {until}.')


def index(origin, architecture, signer):
    """The packages of the maker's repository and the date of its index, once
    its signature is checked."""
    repository = origin['apt'].rstrip('/')
    suite = f'{repository}/dists/{origin["suite"]}'
    key, fingerprint = signer
    release = signed_text(fetch(f'{suite}/InRelease')[1], fetch(key)[1], fingerprint)
    said = dict(re.findall(r'^(\S+): *(.*(?:\n .*)*)$', release, re.M))
    refuse_another_suite(said, origin['suite'])
    path = f'{origin["component"]}/binary-{architecture}/Packages'
    found = re.search(rf'^ ([0-9a-f]{{64}}) +(\d+) {re.escape(path)}$', said.get('SHA256', ''), re.M)
    if not found:
        raise Refused(f'The signed release names no {path}.')
    text = held_to(fetch(f'{suite}/{path}')[1], found[1], int(found[2]), path).decode()
    listed = [dict(re.findall(r'^(\S+): *(.*)$', entry, re.M)) for entry in text.split('\n\n')]
    return [Package(entry['Package'], entry['Version'], entry['Filename'], entry['SHA256'], int(entry['Size']))
            for entry in listed if entry], said.get('Date', 'no date')


def newest(packages, name):
    found = [package for package in packages if package.name == name]
    if len(found) != 1:
        raise Refused(f'The index lists {len(found)} packages named {name}, and one is expected.')
    if not PLAIN.fullmatch(found[0].path):
        raise Refused(f'The index names no plain path for {name}.')
    return found[0]


def upstream(version):
    """A package's version without its epoch and its Debian revision."""
    return version.rpartition(':')[2].rsplit('-', 1)[0]


def order(version):
    found = VERSION.fullmatch(version)
    if not found:
        raise Refused(f'{version!r} is no version this script can compare.')
    return [[int(number) for number in part.split('.')] for part in found.groups('0')]


def bytes_of(repository, package, folder):
    kept = folder / Path(package.path).name
    if kept.is_file():
        data = kept.read_bytes()
        if hashlib.sha256(data).hexdigest() == package.sha256:
            return data
    data = held_to(fetch(f'{repository}/{package.path}')[1], package.sha256, package.size, kept.name)
    kept.write_bytes(data)
    return data


def archives(package):
    """The two tar archives in a Debian package: its scripts and its files."""
    if not package.startswith(b'!<arch>\n'):
        raise Refused('A package is no Debian package.')
    found, at = {}, 8
    while at < len(package):
        name, size, end = package[at:at + 16], package[at + 48:at + 58].strip(), package[at + 58:at + 60]
        part = name.split(b'.')[0].strip().rstrip(b'/')
        if end != b'`\n' or not size.isdigit() or part in found or at + 60 + int(size) > len(package):
            raise Refused('A package cannot be read here: a part of it is cut short, has no size or is there twice.')
        found[part] = package[at + 60:at + 60 + int(size)]
        at += 60 + int(size) + int(size) % 2
    try:
        return [tarfile.open(fileobj=io.BytesIO(found[part])) for part in (b'control', b'data')]
    except (KeyError, tarfile.ReadError) as error:
        raise Refused(f'A package cannot be read here: {error!r}') from error


def is_in(path, folders):
    return any(path == folder or path.startswith(f'{folder}/') for folder in folders)


def contents(system, special, packages):
    """The files root puts in place, and what else a person has to know of."""
    held = Contents()
    also = {origin: path for path, origin in system.get('also', {}).items()}
    for name, package in packages.items():
        control, data = archives(package)
        for member in control:
            if member.isfile() and member.mode & 0o111:
                script = control.extractfile(member).read()
                held.aside[f'{Path(member.name).name} of {name}'] = hashlib.sha256(script).hexdigest()
        for member in data:
            path = member.name.removeprefix('./').rstrip('/')
            inside = path.removeprefix(f'{system["from"]}/') if is_in(path, [system['from']]) else also.get(path)
            if member.isreg():
                held.plain.add(path)
            if member.isdir():
                continue
            if inside is None:
                link = f', a link to {shown(member.linkname)}' if member.linkname else ''
                held.outside[path] = f'{member.mode:04o}{link}'
                continue
            is_left_out = is_in(inside, system.get('leave', [])) and path not in also
            if not member.isreg():
                if is_left_out:
                    continue
                raise Refused(f'{path} is no plain file, and root puts nothing else in place.')
            content = data.extractfile(member).read()
            sha256 = hashlib.sha256(content).hexdigest()
            if is_left_out:
                if not content.startswith(b'\x7fELF'):
                    held.aside[inside] = sha256
                continue
            if inside in held.files:
                raise Refused(f'The packages hold {inside} twice.')
            is_program = member.mode & 0o111
            if is_program:
                held.programs.add(inside)
            group = special.get(inside, {'mode': '0755' if is_program else '0644', 'group': 'root'})
            held.files[inside] = File(group['mode'], group['group'], sha256, len(content))
    missing = sorted({*special, *also.values()} - set(held.files))
    if missing:
        raise Refused(f'The packages hold no {" and no ".join(missing)}.')
    if len(held.files) > MOST_FILES or not all(PLAIN.fullmatch(path) and len(path) <= MOST_PATH for path in held.files):
        raise Refused(f'The root helper takes {MOST_FILES} files at most, each with a plain path.')
    held.files = dict(sorted(held.files.items()))
    return held


def refuse_unusable(recipe, special, held):
    """The installer finds these only once root has put the files in place."""
    missing = sorted({*recipe['links'].values(), *special} - held.programs)
    if missing:
        raise Refused(f'The packages hold no program {" and no program ".join(missing)}.')
    entry = recipe.get('desktop', {}).get('entry')
    if entry and (entry if '/' in entry else f'usr/share/applications/{entry}') not in held.plain:
        raise Refused(f'The packages hold no launcher entry {entry}.')


def list_text(files):
    return ''.join(f'{file.sha256}  {file.mode} {file.group} {path}\n' for path, file in files.items())


def rule_for(rule, packages, files):
    """The rule with this release in place of the one it lists."""
    return {**rule, 'release': {
        'version': upstream(packages[0].version),
        'packages': {package.name: {'version': package.version, 'path': package.path, 'sha256': package.sha256,
                                    'bytes': package.size}
                     for package in packages},
        'files': len(files),
        'bytes': sum(file.size for file in files.values()),
        'list_sha256': hashlib.sha256(list_text(files).encode()).hexdigest(),
    }}


def written(rule):
    return json.dumps(rule, indent=2) + '\n'


def listed_packages(rule):
    return [Package(name, package['version'], package['path'], package['sha256'], package['bytes'])
            for name, package in rule['release']['packages'].items()]


def all_of(repository, packages, folder):
    return {package.name: bytes_of(repository, package, folder) for package in packages}


def shown(path):
    return path if path.isprintable() else repr(path)


def changed_modes(old, new):
    """Each path that came, went or has another mode."""
    for path in sorted({*old, *new}):
        if path not in old:
            yield f'{shown(path)}: {new[path]}, new'
        elif path not in new:
            yield f'{shown(path)}: {old[path]}, gone'
        elif old[path] != new[path]:
            yield f'{shown(path)}: {old[path]} was, {new[path]} is'


def told(title, lines):
    return [f'{title}\n' + '\n'.join(f'  {line}' for line in lines)] if lines else []


def told_outside(folder, old, new):
    return told(f'Outside {folder}, where root puts nothing:', list(changed_modes(old, new)))


def changes(before, after):
    """What a person reads before they accept a release."""
    old, new = before.files, after.files
    modes = [{path: f'{file.mode} {file.group}' for path, file in files.items() if path in old and path in new}
             for files in (old, new)]
    other = sum(old[path].sha256 != new[path].sha256 for path in modes[0])
    left_out = sorted(name for name in {*before.aside, *after.aside} if before.aside.get(name) != after.aside.get(name))
    return [
        f'{other} of {len(old)} files have other contents.',
        *told('New files:', sorted(set(new) - set(old))),
        *told('Files that went:', sorted(set(old) - set(new))),
        *told('Files with other permissions:', list(changed_modes(*modes))),
        *told('Left out, and changed. Read these, since they may set up something new:', [shown(name) for name in left_out]),
    ]


def look(app, folder, recipes=RECIPES, rules=RULES, signers=SIGNERS):
    """The rule for the maker's newest release, and what to say of it."""
    recipe = tomllib.loads((recipes / f'{app}.toml').read_text())
    rule = json.loads((rules / f'{app}.json').read_text())
    system, origin = recipe['system'], recipe['origin']
    special, title = rule.get('special', {}), rule['title']
    published, dated = index(origin, recipe['assets'][MACHINE], signers[app])
    packages = [newest(published, name) for name in origin['packages']]
    listed = {package.name: package.version for package in listed_packages(rule)}
    for package in packages:
        if order(package.version) < order(listed.get(package.name, package.version)):
            raise Refused(f'The maker offers {package.name} {package.version}, '
                          f'and CrowbarOS lists the newer {listed[package.name]}.')
    repository = origin['apt'].rstrip('/')
    after = contents(system, special, all_of(repository, packages, folder))
    refuse_unusable(recipe, special, after)
    new = rule_for(rule, packages, after.files)
    said = [f'Signed with the key {signers[app][1]}. The index is of {dated}.',
            *(f'{package.name} {package.version} at {package.path}, and CrowbarOS lists '
              f'{listed.get(package.name, "none")}.' for package in packages)]
    if new == rule:
        return new, '\n'.join([f'CrowbarOS lists the newest release, {title} {new["release"]["version"]}.', *said])
    said.insert(0, f'CrowbarOS lists another release than the newest, {title} {new["release"]["version"]}.')
    said.append(f'{new["release"]["files"]} files, {new["release"]["bytes"]:,} bytes.')
    try:
        before = contents(system, special, all_of(repository, listed_packages(rule), folder))
        said += changes(before, after)
    except Refused as why:
        before = Contents()
        said.append(f'What changed is not known, since the release before cannot be read: {why}')
    said += told_outside(system['from'], before.outside, after.outside)
    return new, '\n'.join(said)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('app', choices=sorted(SIGNERS))
    parser.add_argument('--write', action='store_true')
    parser.add_argument('--packages', type=Path)
    asked = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        folder = asked.packages or Path(temporary)
        folder.mkdir(parents=True, exist_ok=True)
        rule, said = look(asked.app, folder)
    print(said)
    path = RULES / f'{asked.app}.json'
    if asked.write and path.read_text() != written(rule):
        path.write_text(written(rule))
        print(f'Wrote {path.relative_to(ROOT)}.')


if __name__ == '__main__':
    try:
        main()
    except Refused as refusal:
        sys.exit(str(refusal))
