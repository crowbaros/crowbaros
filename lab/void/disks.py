#!/usr/bin/env python3
"""List the disks finished lab runs left, and release the ones you name.

    lab/void/disks.py                          list each disk, and why it is kept or can go
    lab/void/disks.py release RUN...           check the named runs and change nothing
    lab/void/disks.py release --delete RUN...  delete the disk of each named run
    lab/void/disks.py hold RUN...              keep a disk until `unhold`
    lab/void/disks.py unhold RUN...            let it go again

RUN is a name from the list, such as void-desktop-checks/20260101T120000-abcd1234.
A release deletes one file, the run's disk.raw. The record, firmware, logs,
results and captures stay. It holds the lock a starting guest takes, and
refuses a disk its run's record does not own.
"""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import errno
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import guest

FOLDERS = ('void-desktop-checks', 'void-compositor-checks', 'void-claude-checks', 'void-launch-timing')
RUN = re.compile(rf'({"|".join(FOLDERS)})/([0-9]{{8}}T[0-9]{{6}}-[a-z0-9_]{{8}})')
HOLD = 'disk.hold'
ASIDE = f'{guest.DISK_NAME}.releasing'
SMALL_FILE = 1 << 16
FOLDER = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
FILE = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK


class Kept(Exception):
    """Why a run's disk stays."""


class Gone(Exception):
    """The run has no disk."""


@dataclass(frozen=True)
class Claim:
    """A finished run whose lock is held and whose disk was verified."""
    name: str
    folder: int
    entry: str
    disk: int
    size: int
    allocated: int


@contextmanager
def claim(name, held_ok=False):
    """Hold the lock of the finished run `name` and yield its disk, or raise
    Kept or Gone."""
    opened = []

    def reach(path, flags, folder=None, what='it'):
        try:
            opened.append(os.open(path, flags, dir_fd=folder))
        except OSError as error:
            if error.errno in (errno.ELOOP, errno.ENOTDIR):
                raise Kept(f'{what} is a link or not a folder') from None
            raise Kept(f'{what} cannot be opened: {error.strerror}') from None
        return opened[-1]

    try:
        found = RUN.fullmatch(name)
        if not found:
            raise Kept('it is not the name of a lab run')
        folder = reach(guest.ROOT, os.O_RDONLY | os.O_DIRECTORY)
        for part in ('.lab', *found.groups()):
            folder = reach(part, FOLDER, folder, part)
        if os.fstat(folder).st_uid != os.getuid():
            raise Kept('another user owns the run')
        find_disk(folder)
        lock = reach(guest.LOCK_NAME, os.O_RDWR | os.O_NOFOLLOW, folder, guest.LOCK_NAME)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Kept('the run or its guest is still going') from None
        entry = find_disk(folder)
        record = read_record(folder, reach)
        if record.get('workspace') != str(guest.ROOT / '.lab' / name):
            raise Kept('its record is for another folder')
        if record.get('image') != str(guest.void_base.BASE_DISK):
            raise Kept('its record names another image')
        if not held_ok and _entry(folder, HOLD) is not None:
            raise Kept('it is on hold')
        check_guest_is_gone(folder, reach)
        disk = reach(entry, FILE, folder, entry)
        info = os.fstat(disk)
        check_ownership(info, os.fstat(folder), record)
        check_unused(disk)
        yield Claim(name, folder, entry, disk, info.st_size, info.st_blocks * 512)
    except OSError as error:
        raise Kept(str(error)) from error
    finally:
        for descriptor in reversed(opened):
            os.close(descriptor)


def _entry(folder, name):
    try:
        return os.stat(name, dir_fd=folder, follow_symlinks=False)
    except FileNotFoundError:
        return None


def find_disk(folder):
    """The name of the run's disk, which is ASIDE when a release of it was stopped."""
    found = [name for name in (guest.DISK_NAME, ASIDE) if _entry(folder, name) is not None]
    if not found:
        raise Gone('it has no disk')
    if len(found) > 1:
        raise Kept(f'it has both {guest.DISK_NAME} and {ASIDE}')
    return found[0]


def _read(folder, name, reach):
    descriptor = reach(name, FILE, folder, name)
    if not stat.S_ISREG(os.fstat(descriptor).st_mode):
        raise Kept(f'{name} is not a regular file')
    data = os.read(descriptor, SMALL_FILE + 1)
    if len(data) > SMALL_FILE:
        raise Kept(f'{name} is too large')
    return data


def read_record(folder, reach):
    try:
        record = json.loads(_read(folder, guest.RECORD_NAME, reach))
    except (ValueError, RecursionError):
        raise Kept('its record cannot be read') from None
    if not isinstance(record, dict):
        raise Kept('its record cannot be read')
    return record


def check_guest_is_gone(folder, reach):
    """Refuse while the process a leftover pid file names is alive. The lock
    already says the guest is gone, so this only adds caution."""
    if _entry(folder, 'qemu.pid') is None:
        return
    try:
        pid = int(_read(folder, 'qemu.pid', reach))
        if pid < 1:
            raise ValueError
        os.kill(pid, 0)
    except ProcessLookupError:
        return
    except (ValueError, OverflowError):
        raise Kept('its pid file cannot be read') from None
    except PermissionError:
        pass
    raise Kept('the process its pid file names is alive')


def check_ownership(disk, folder, record):
    """Refuse a disk that is not the one file this run made."""
    if not stat.S_ISREG(disk.st_mode):
        raise Kept('its disk is not a regular file')
    if disk.st_uid != os.getuid() or disk.st_dev != folder.st_dev:
        raise Kept('its disk belongs to another user or filesystem')
    if disk.st_nlink != 1:
        raise Kept('its disk has another name elsewhere')
    if record.get('disk') != {'name': guest.DISK_NAME, 'inode': disk.st_ino}:
        raise Kept('its record does not say this run made this disk')


def check_unused(disk):
    """Refuse a disk another program has open. The kernel grants a write lease
    only on a file nobody else has open, and the lease lasts until the disk is
    closed."""
    try:
        fcntl.fcntl(disk, fcntl.F_SETSIG, signal.SIGURG)
        fcntl.fcntl(disk, fcntl.F_SETLEASE, fcntl.F_WRLCK)
    except BlockingIOError:
        raise Kept('another program has its disk open') from None
    except OSError as error:
        raise Kept(f'the filesystem cannot say whether its disk is in use: {error.strerror}') from None


def free_space(folder):
    """The bytes free where `folder` is, once its filesystem has written what it holds back."""
    subprocess.run(['sync', '--file-system', folder], check=False)
    info = os.statvfs(folder)
    return info.f_bavail * info.f_frsize


def gib(count):
    return f'{count / (1 << 30):.2f} GiB'


def sizes(claimed):
    return f'{gib(claimed.size)} apparent, {gib(claimed.allocated)} allocated'


def delete(claimed):
    """Delete the claimed disk and no other file. It first gets the name ASIDE,
    so a file put in its place since the claim is found and put back."""
    folder, moved = claimed.folder, claimed.entry != ASIDE
    if moved:
        if _entry(folder, ASIDE) is not None:
            raise Kept(f'{ASIDE} is another file')
        try:
            os.rename(claimed.entry, ASIDE, src_dir_fd=folder, dst_dir_fd=folder)
        except FileNotFoundError:
            raise Kept('its disk was replaced') from None
    try:
        there = _entry(folder, ASIDE)
        if there is None or not os.path.samestat(os.fstat(claimed.disk), there):
            raise Kept('its disk was replaced')
        os.unlink(ASIDE, dir_fd=folder)
    except BaseException:
        if moved:
            put_back(folder)
        raise


def put_back(folder):
    """Give ASIDE the disk's name again, unless another file has taken it."""
    moved = _entry(folder, ASIDE)
    if moved is None:
        return
    try:
        if stat.S_ISDIR(moved.st_mode):
            os.rename(ASIDE, guest.DISK_NAME, src_dir_fd=folder, dst_dir_fd=folder)
        else:
            os.link(ASIDE, guest.DISK_NAME, src_dir_fd=folder, dst_dir_fd=folder, follow_symlinks=False)
            os.unlink(ASIDE, dir_fd=folder)
    except OSError as error:
        raise Kept(f'the file found at {guest.DISK_NAME} is now {ASIDE} and could not be put back: {error.strerror}') from None


def release(name, really=False):
    """Say what deleting the disk of the run `name` would do, or delete it."""
    folder = guest.ROOT / '.lab' / name
    with claim(name) as claimed:
        about = sizes(claimed)
        if not really:
            print(f'{name}: would delete its disk, {about}')
            return
        before = free_space(folder)
        delete(claimed)
    try:
        change = f'Free space changed by {(free_space(folder) - before) / (1 << 30):+.2f} GiB'
    except OSError as error:
        change = f'The change in free space is unknown: {error.strerror}'
    print(f'{name}: deleted its disk, {about}. {change}')


def hold(name):
    with claim(name, held_ok=True) as claimed:
        if _entry(claimed.folder, HOLD) is None:
            os.close(os.open(HOLD, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=claimed.folder))
    print(f'{name}: on hold')


def unhold(name):
    with claim(name, held_ok=True) as claimed:
        if _entry(claimed.folder, HOLD) is not None:
            os.unlink(HOLD, dir_fd=claimed.folder)
    print(f'{name}: no longer on hold')


def show():
    """List every run that has a disk."""
    without = 0
    for kind in FOLDERS:
        place = guest.ROOT / '.lab' / kind
        for entry in sorted(os.listdir(place)) if place.is_dir() else ():
            name = f'{kind}/{entry}'
            try:
                with claim(name) as claimed:
                    print(f'can go  {name}: {sizes(claimed)}')
            except Gone:
                without += 1
            except Kept as reason:
                print(f'kept    {name if name.isprintable() else ascii(name)}: {reason}')
    print(f'{without} more runs have no disk')


def each(names, act):
    """Call `act` for each run and return whether every one was allowed."""
    refused = False
    for name in names:
        try:
            act(name)
        except Gone as reason:
            print(f'{name}: nothing to do, {reason}')
        except Kept as reason:
            refused = True
            print(f'{name if name.isprintable() else ascii(name)}: kept, {reason}')
    return not refused


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command')
    commands.add_parser('list', help='list each disk, and why it is kept or can go (default)')
    for command, summary in (('release', 'check the named runs, and delete their disks with --delete'),
                             ('hold', 'keep a disk until unhold'), ('unhold', 'let a held disk go again')):
        added = commands.add_parser(command, help=summary)
        added.add_argument('runs', nargs='+', metavar='RUN')
        if command == 'release':
            added.add_argument('--delete', action='store_true', help='delete the disks instead of only checking')
    args = parser.parse_args(argv)
    if args.command in (None, 'list'):
        show()
        return 0
    if args.command == 'release':
        allowed = each(args.runs, lambda name: release(name, args.delete))
        if not args.delete:
            print('Nothing was deleted. Add --delete to delete these disks. Blocks a disk shares with '
                  'another file stay in use, so free space may grow by less than its allocated size.')
        return int(not allowed)
    return int(not each(args.runs, hold if args.command == 'hold' else unhold))


if __name__ == '__main__':
    raise SystemExit(main())
