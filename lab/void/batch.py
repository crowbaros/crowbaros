"""Runs several desktop scenarios from one fresh build.

The build is pinned to the checkout it was made from and the image it left.
Each scenario then boots its own copy of that image in a run of its own. When
the checkout or the image changes, the rest of the batch does not run.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import time

import guest

void_base = guest.void_base


class StaleBuild(RuntimeError):
    """The checkout or the image is no longer the one that was pinned."""


def _git(*arguments):
    return subprocess.check_output(['git', *arguments], cwd=void_base.ROOT)


def source_state():
    """What the checkout holds: its revision, whether it is dirty, and a digest
    of every change that is not committed."""
    digest = hashlib.sha256(_git('diff', 'HEAD', '--binary', '--no-ext-diff', '--no-textconv'))
    for name in sorted(filter(None, _git('ls-files', '--others', '--exclude-standard', '-z').split(b'\0'))):
        path = Path(void_base.ROOT) / os.fsdecode(name)
        mode = path.lstat().st_mode
        digest.update(b'\0'.join((name, oct(mode).encode(), b'')))
        if stat.S_ISLNK(mode):
            digest.update(os.fsencode(os.readlink(path)))
        elif stat.S_ISREG(mode):
            digest.update(void_base.sha256(path).encode())
    return {'revision': _git('rev-parse', 'HEAD').decode().strip(),
            'dirty': bool(_git('status', '--porcelain')),
            'changes_sha256': digest.hexdigest()}


def image_state():
    """The identity of Base's image. A build puts a new file in its place."""
    info = os.stat(void_base.BASE_DISK, follow_symlinks=False)
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


class SharedBuild:
    """One fresh build, pinned for every scenario of a batch."""

    def __init__(self, log):
        self.log = log
        self.source = source_state()
        self.options = list(guest.BUILD_OPTIONS)
        self.programs = guest.build_base(log)
        self.image = image_state()
        if void_base.image.image_file(void_base.BASE_DISK) not in Path(log).read_text(errors='replace').splitlines():
            raise StaleBuild('The image is not the one this batch built. Another build replaced it')
        self.image_sha256 = void_base.sha256(void_base.BASE_DISK)
        self.guest = None

    def check(self):
        """Raise StaleBuild unless the checkout and the image are the pinned ones."""
        now = source_state()
        changed = [label for key, label in (('revision', 'the revision'), ('dirty', 'the dirty state'),
                                            ('changes_sha256', 'an uncommitted file'))
                   if now[key] != self.source[key]]
        try:
            if image_state() != self.image:
                changed.append('the image')
        except FileNotFoundError:
            changed.append('the image')
        if list(guest.BUILD_OPTIONS) != self.options:
            changed.append('the build options')
        if changed:
            raise StaleBuild(f'The shared build is stale. Changed since it began: {", ".join(changed)}')

    def record(self):
        return {'log': str(self.log), 'image_sha256': self.image_sha256, 'options': self.options, **self.source}

    def attach(self, vm):
        """Name this build in the record of a run that boots it."""
        self.guest = vm
        vm.record(build=self.record())


def run(names, run_scenario):
    """Build once, then call `run_scenario(name, shared)` for each scenario in turn."""
    runs = guest.ROOT / '.lab/void-desktop-batches'
    runs.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix=time.strftime('%Y%m%dT%H%M%S-'), dir=runs))
    rows = [{'scenario': name, 'result': 'not run'} for name in names]
    summary = {'build': None, 'stopped': None, 'scenarios': rows}

    def save():
        (folder / 'batch.json').write_text(json.dumps(summary, indent=2) + '\n')

    print(f'Building once for {", ".join(names)}; the output goes to {folder / "build.log"}', flush=True)
    try:
        save()
        shared = SharedBuild(folder / 'build.log')
        summary['build'] = shared.record()
        for row in rows:
            shared.check()
            shared.guest = None
            row['result'] = 'interrupted'
            save()
            try:
                row['result'] = 'failed' if run_scenario(row['scenario'], shared) else 'passed'
            except StaleBuild:
                row['result'] = 'failed'
                raise
            finally:
                row['run'] = str(shared.guest.work) if shared.guest else None
            if shared.guest.running():
                raise RuntimeError(f'The guest of {row["scenario"]} did not stop')
    except BaseException as error:
        summary['stopped'] = str(error) if isinstance(error, Exception) else repr(error)
        if not isinstance(error, Exception):
            raise
    finally:
        save()
        for row in rows:
            print(f'{row["scenario"]}: {row["result"]}' + (f' in {row["run"]}' if row.get('run') else ''))
        if summary['stopped']:
            print(f'The batch stopped. {summary["stopped"]}')
        print(f'Batch record: {folder / "batch.json"}', flush=True)
    return int(any(row['result'] != 'passed' for row in rows))
