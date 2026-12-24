"""Leave in target/ only the builds CI's own Cargo commands use, before main caches it.

Each cache starts from the one before it, so without this it keeps every
older build of every crate. Cargo names the files each command uses, and a unit
of target/debug/build with none of them goes. The commands then run again, so
anything removed by mistake is back in the cache.
"""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
WITHOUT_GPUI = ['crowbaros-calc', 'crowbaros-monitor', 'crowbaros-software', 'crowbaros-theme-studio']
DESKTOP_CHECKS = ['libs/crowbar-theme/tests/fixtures/saved-appearance/journey.py',
                  'libs/crowbar-spelling/tests/fixtures/desktop.py']


def lint(names, *features):
    return ['cargo', 'clippy', '--locked', *features, *chosen(names), '--', '-D', 'warnings']


def test(names, *features):
    return ['cargo', 'test', '--locked', *features, *chosen(names), '--no-run']


def chosen(names):
    return [arg for name in names for arg in ('-p', name)]


def rust(packages):
    tested = [name for name in packages if name not in ('xtask', 'crowbar-lever')]
    return [command for names, tests in ((packages, tested), (['crowbar-lever'], ['crowbar-lever']))
            for command in (lint(names, '--all-targets', '--all-features'), lint(names), test(tests, '--all-features'))]


def interface(packages):
    return [lint(packages, '--all-targets', '--all-features'), lint(packages), test(packages, '--all-features'),
            lint(WITHOUT_GPUI, '--no-default-features', '--all-targets'), test(WITHOUT_GPUI, '--no-default-features'),
            *desktop_checks(packages)]


def desktop_checks(packages):
    """The builds the desktop checks ask Cargo for, without starting them."""
    commands = []

    def note(command, **_):
        commands.append([arg for arg in command if not arg.startswith('--message-format')])
        return b''

    for path in DESKTOP_CHECKS:
        with patch.object(subprocess, 'check_output', note):
            runpy.run_path(str(ROOT / path))['binaries'](packages)
    return commands


def files_used(command):
    """The files Cargo names for a command, and how many of its units it had to build."""
    place = command.index('--') if '--' in command else len(command)
    command = [*command[:place], '--message-format=json-render-diagnostics', *command[place:]]
    files, built = set(), 0
    for line in subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout.splitlines():
        message = json.loads(line)
        if message['reason'] == 'compiler-artifact':
            files.update(message['filenames'])
            built += not message['fresh']
        elif message['reason'] == 'build-script-executed':
            files.add(message['out_dir'])
    return files, built


def prune(units, files):
    """Removes each unit that holds none of `files`, and returns how many went and stayed.
    Cargo names a program by its hard link outside the unit, so files match by inode."""
    paths = [Path(name) for name in files]
    inodes = {(at.st_dev, at.st_ino) for at in (path.stat() for path in paths if path.is_file())}
    folders = {parent for path in paths if path.is_dir() for parent in (path.resolve(), *path.resolve().parents)}

    def used(unit):
        return unit.resolve() in folders or any(
            (at.st_dev, at.st_ino) in inodes for at in (path.stat() for path in unit.rglob('*') if path.is_file()))

    found = [unit for unit in units.glob('*/*') if unit.is_dir()]
    stale = [unit for unit in found if not used(unit)]
    if found and len(stale) == len(found):
        print(f'::warning title=Build cache::Cargo named no file in {units}, so no old build was removed.')
        return 0, len(found)
    for unit in stale:
        shutil.rmtree(unit)
    return len(stale), len(found) - len(stale)


def main():
    kind = sys.argv[1]
    commands = {'rust': rust, 'interface': interface}[kind](os.environ[f'{kind.upper()}_PACKAGES_ALL'].split())
    files = set().union(*(files_used(command)[0] for command in commands))
    gone, stayed = prune(Path('target/debug/build'), files)
    rebuilt = sum(files_used(command)[1] for command in commands)
    print(f'Removed {gone} old builds and kept {stayed}. Built {rebuilt} again.')


if __name__ == '__main__':
    main()
