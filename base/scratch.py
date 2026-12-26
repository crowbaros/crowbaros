"""A short, private folder for a run's temporary files, checked before the run starts."""
from contextlib import contextmanager
import errno
import os
from pathlib import Path
import re
import shutil
import socket
import sqlite3
import stat
import sys
import tempfile

SETTING = 'CROWBAR_SCRATCH'
STANDARD = (Path('/var/tmp'), Path('/tmp'))
STANDARD_PARTS = {Path('/'), Path('/var'), *STANDARD}
PREFIX = 'cb-'
FOLDER_BYTES = 48
SOCKET_BYTES = 107
PROBE_BYTES = 1 << 20
MAX_LINKS = 40


class ScratchError(Exception):
    """No safe scratch folder fits, or one check of a folder failed."""


def available_memory():
    """The bytes of memory Linux reports as available, or None when unknown."""
    try:
        found = re.search(r'^MemAvailable:\s+(\d+) kB', Path('/proc/meminfo').read_text(), re.M)
    except OSError:
        return None
    return int(found[1]) * 1024 if found else None


@contextmanager
def scratch(need_bytes, need_inodes=1000, *, environ=os.environ, candidates=STANDARD,
            memory_available=available_memory):
    """Yield a new private folder with room for the run, and remove it afterwards."""
    folder = _choose(need_bytes, need_inodes, environ, candidates, memory_available)
    try:
        yield folder
    finally:
        _remove(folder)


def run_environment(folder, environ=os.environ):
    """A copy of `environ` whose temporary files go in `folder`."""
    return {**environ, 'TMPDIR': str(folder)}


def check_path_length(folder, limit=FOLDER_BYTES):
    """Raise ScratchError when the path of `folder` is over `limit` bytes."""
    length = len(os.fsencode(folder))
    if length > limit:
        raise ScratchError(f'the path is too long for sockets: {length} bytes, and at most {limit} fit')


def root_is_unmapped(uid_map=Path('/proc/self/uid_map')):
    """Whether this user namespace shows root's files as another user's."""
    try:
        rows = [line.split()[:2] for line in Path(uid_map).read_text().splitlines()]
        return ['0', '0'] not in rows
    except OSError:
        return False


def _owners(path):
    """Who may own `path`. In a sandbox the standard folders show the owner of unmapped files."""
    owners = {0, os.getuid()}
    if path in STANDARD_PARTS and root_is_unmapped():
        owners.add(int(Path('/proc/sys/kernel/overflowuid').read_text()))
    return owners


def check_path_safety(folder):
    """Raise ScratchError when another user could redirect `folder`; return it without links."""
    if not Path(folder).is_absolute():
        raise ScratchError('the path is not absolute')
    current, pending, links = Path('/'), list(Path(folder).parts[1:]), 0
    _check_directory(os.lstat(current), _owners(current))
    while pending:
        part = pending.pop(0)
        if part == '..':
            current = current.parent
            continue
        info = os.lstat(current / part)
        if not stat.S_ISLNK(info.st_mode):
            current = current / part
            _check_directory(info, _owners(current))
            continue
        links += 1
        if info.st_uid != 0:
            raise ScratchError('the path goes through a link that root does not own')
        if links > MAX_LINKS:
            raise ScratchError('the path goes through too many links')
        target = Path(os.readlink(current / part))
        if target.is_absolute():
            current = Path('/')
        pending = [name for name in target.parts if name != '/'] + pending
    return current


def check_socket(folder):
    """Raise ScratchError unless `folder` takes a socket with the longest path Linux allows."""
    room = SOCKET_BYTES - len(os.fsencode(folder)) - 1
    if room < 1:
        raise ScratchError('the path is too long for sockets')
    path = Path(folder) / ('s' * room)
    try:
        with socket.socket(socket.AF_UNIX) as probe:
            probe.bind(str(path))
    except OSError as error:
        raise ScratchError(f'a socket cannot be made there: {error.strerror or "bind failed"}') from None
    finally:
        path.unlink(missing_ok=True)


def check_sqlite(folder):
    """Raise ScratchError unless `folder` holds a working SQLite database in WAL mode."""
    path = Path(folder) / 'probe.db'
    try:
        _write_database(path)
        if _read_database(path) != [(1,)]:
            raise ScratchError('a SQLite database there does not read back')
    except sqlite3.Error as error:
        raise ScratchError(f'a SQLite database cannot be used there: {error}') from None
    finally:
        for suffix in ('', '-wal', '-shm', '-journal'):
            Path(f'{path}{suffix}').unlink(missing_ok=True)


def check_space(folder, need_bytes, need_inodes):
    """Raise ScratchError when the filesystem reports too few free bytes or inodes."""
    info = os.statvfs(folder)
    free = info.f_bavail * info.f_frsize
    if free < need_bytes:
        raise ScratchError(f'too little space: {_mib(free)} MiB free, {_mib(need_bytes)} MiB needed')
    if info.f_files and info.f_favail < need_inodes:
        raise ScratchError(f'too few inodes: {info.f_favail} free, {need_inodes} needed')


def check_memory(need_bytes, available):
    """Raise ScratchError when a memory-backed folder would take over half of `available`."""
    if available is not None and need_bytes > available // 2:
        raise ScratchError(f'it is held in memory, and {_mib(need_bytes)} MiB is over half of the '
                           f'{_mib(available)} MiB available')


def is_memory_backed(folder, mountinfo=Path('/proc/self/mountinfo')):
    """Whether `folder`, a path without links, is on a tmpfs or ramfs."""
    try:
        lines = Path(mountinfo).read_bytes().splitlines()
    except OSError:
        return False
    folder, longest, kind = Path(folder), -1, b''
    for line in lines:
        mount, _, source = line.partition(b' - ')
        point = Path(os.fsdecode(_unescape(mount.split()[4])))
        if folder.is_relative_to(point) and len(point.parts) >= longest:
            longest, kind = len(point.parts), source.split()[0]
    return kind in (b'tmpfs', b'ramfs')


def _choose(need_bytes, need_inodes, environ, candidates, memory_available):
    setting = next((name for name in (SETTING, 'TMPDIR') if environ.get(name)), None)
    if setting:
        candidates = [Path(environ[setting])]
    reasons = []
    for candidate in candidates:
        label = setting or (str(candidate) if candidate in STANDARD else 'a candidate folder')
        try:
            return _prepare(candidate, need_bytes, need_inodes, memory_available)
        except ScratchError as error:
            reasons.append(f'{label}: {error}')
            if not setting:
                print(f'Scratch space passed over {reasons[-1]}', file=sys.stderr)
    raise ScratchError(f'No usable scratch space. {"; ".join(reasons)}. Set {SETTING} to a short, '
                       f'private folder with at least {_mib(need_bytes)} MiB free.')


def _prepare(candidate, need_bytes, need_inodes, memory_available):
    try:
        resolved = check_path_safety(candidate)
        check_path_length(candidate / f'{PREFIX}{"x" * 8}')
        folder = Path(tempfile.mkdtemp(prefix=PREFIX, dir=candidate))
        try:
            _check_folder(folder, resolved, need_bytes, need_inodes, memory_available)
        except BaseException:
            _remove(folder)
            raise
        return folder
    except (OSError, ValueError) as error:
        raise ScratchError(_describe(error)) from None


def _check_folder(folder, resolved, need_bytes, need_inodes, memory_available):
    check_path_length(folder)
    check_space(folder, need_bytes, need_inodes)
    in_memory = is_memory_backed(resolved)
    if in_memory:
        check_memory(need_bytes, memory_available())
    check_socket(folder)
    check_sqlite(folder)
    _check_write(folder / 'probe', need_bytes, in_memory)


def _check_write(path, need_bytes, in_memory):
    try:
        with path.open('xb') as probe:
            if in_memory:
                probe.write(bytes(PROBE_BYTES))
            elif need_bytes:
                os.posix_fallocate(probe.fileno(), 0, need_bytes)
    finally:
        path.unlink(missing_ok=True)


def _write_database(path):
    database = sqlite3.connect(path)
    try:
        if database.execute('PRAGMA journal_mode=WAL').fetchone() != ('wal',):
            raise ScratchError('SQLite cannot use WAL mode there')
        database.execute('CREATE TABLE probe (value INTEGER)')
        database.execute('INSERT INTO probe VALUES (1)')
        database.commit()
    finally:
        database.close()


def _read_database(path):
    database = sqlite3.connect(path)
    try:
        return database.execute('SELECT value FROM probe').fetchall()
    finally:
        database.close()


def _check_directory(info, owners):
    if not stat.S_ISDIR(info.st_mode):
        raise ScratchError('the path is not a folder')
    if info.st_uid not in owners:
        raise ScratchError('the path goes through a folder another user owns')
    if info.st_mode & 0o022 and not info.st_mode & stat.S_ISVTX:
        raise ScratchError('the path goes through a folder others can write to without the sticky bit')


def _describe(error):
    code = getattr(error, 'errno', None)
    if code == errno.EDQUOT:
        return 'the disk quota is too small for this run'
    if code == errno.ENOSPC:
        return 'the filesystem ran out of space'
    return getattr(error, 'strerror', None) or 'the path is not valid'


def _unescape(field):
    return re.sub(rb'\\([0-7]{3})', lambda found: bytes([int(found[1], 8)]), field)


def _mib(count):
    return -(-count // (1 << 20))


def _remove(folder):
    try:
        shutil.rmtree(folder)
    except OSError as error:
        print(f'Could not remove scratch folder {folder.name}: {error.strerror}', file=sys.stderr)
