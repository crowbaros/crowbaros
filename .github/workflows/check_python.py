import os
import shutil
import subprocess
import sys

from classify import ROOT, is_doc


def sources(repo):
    tracked = subprocess.check_output(['git', 'ls-files', '-z', '--', '*.py'], cwd=repo)
    return [os.fsdecode(path) for path in tracked.split(b'\0') if path and not is_doc(path)]


if __name__ == '__main__':
    if not shutil.which('ruff'):
        sys.exit('The Python check needs Ruff on PATH. See the pinned release in .github/workflows/ci.yml.')
    scripts = sources(ROOT)
    subprocess.run([sys.executable, '-m', 'py_compile', '--', *scripts], cwd=ROOT, check=True)
    result = subprocess.run([
        'ruff', 'check', '--isolated', '--no-cache', '--ignore-noqa', '--target-version', 'py311',
        '--select', 'F,E4,E7,E9,RUF100', '--', *scripts,
    ], cwd=ROOT)
    sys.exit(result.returncode)
