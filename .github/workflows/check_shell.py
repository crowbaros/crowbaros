import os
import re
import shutil
import subprocess
import sys

from classify import ROOT, is_base_shell


def sources(repo):
    tracked = subprocess.check_output(['git', 'ls-files', '-z', '--', 'base/'], cwd=repo)
    return [os.fsdecode(path) for path in tracked.split(b'\0') if is_base_shell(repo, path)]


def check(repo):
    scripts = sources(repo)
    if not scripts:
        sys.exit('No tracked Base shell scripts found.')
    for script in scripts:
        if re.search(rb'^[ \t]*#[ \t]*shellcheck[ \t]+.*\bdisable=', (repo / script).read_bytes(), re.M):
            sys.exit(f'{script}: remove the ShellCheck suppression and fix the underlying issue.')
        parsed = subprocess.run(['sh', '-n', script], cwd=repo)
        if parsed.returncode:
            return parsed.returncode
    if not shutil.which('shellcheck'):
        sys.exit('The Base shell check needs ShellCheck on PATH.')
    print(f'Checking {len(scripts)} Base shell scripts for unquoted arguments.', flush=True)
    return subprocess.run([
        'shellcheck', '--norc', '--shell=sh', '--include=SC2086', '--', *scripts,
    ], cwd=repo).returncode


if __name__ == '__main__':
    sys.exit(check(ROOT))
