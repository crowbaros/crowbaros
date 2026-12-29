#!/usr/bin/env python3
"""Record which checkout made each Cargo output folder, and release the ones a person names.

A build started through `capacity.py` marks the target and intermediate folders
it creates. `outputs.py list` shows them. `outputs.py release ID...` says what
it would remove, and `--remove` removes it. Only what Cargo is known to write
is removed, and only while the marks agree and nothing uses the folder.
Anything else is kept, and the reason is printed.
"""
import argparse
import contextlib
from dataclasses import dataclass, field
import errno
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import signal
import stat
import subprocess
import sys
import time

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

FOLDER_SETTING = "CROWBAR_OUTPUTS_DIR"
SETTING = "CROWBAR_OUTPUTS"
MARKER = ".crowbar-output.json"
TRASH = ".crowbar-released-"
TAG = "CACHEDIR.TAG"
TAG_TEXT = (b"Signature: 8a477f597d28d172789f06886806bc55\n"
            b"# This file is a cache directory tag created by CrowbarOS for Cargo.\n"
            b"# For information about cache directory tags see https://bford.info/cachedir/\n")
FIELDS = {"version", "id", "kind", "folder", "inode", "checkout", "checkout_inode", "products", "shared"}
IDENTIFIER = re.compile(r"[0-9a-f]{12}")
BUILDS = {"b", "bench", "build", "c", "check", "clippy", "d", "doc", "nextest", "r", "run", "rustc", "t", "test"}
NEXTEST_BUILDS = {"archive", "bench", "list", "r", "run"}
ONLY_SAYS = re.compile(r"--(help|version|list|explain)(=.*)?|-[qv]*[hV]")
TAKES_VALUE = re.compile(r"--(bin|example|test|bench|package|exclude|features|jobs|profile|target|color|message-format)"
                         r"|-[qv]*[pFj]")
CARGO_LOCK = re.compile(r"\.cargo(-[a-z]+)?-lock")
CARGO_FILES = {".rustc_info.json", ".rustdoc_fingerprint.json", ".future-incompat-report.json"}
CARGO_FOLDERS = {"build", "deps", "incremental", ".fingerprint"}
LIBRARIES = {"lib": (".rlib", ".rmeta"), "rlib": (".rlib", ".rmeta"), "dylib": (".so",), "cdylib": (".so",),
             "proc-macro": (".so",), "staticlib": (".a",)}
HASH = re.compile(r"[0-9a-f]{16}")
UNIT = re.compile(r"-[0-9a-f]{16}(?=\.|$)")
HASHED = re.compile(r".+-[0-9a-f]{16}(\..*)?")
HASHED_SESSIONS = re.compile(r".+-[0-9a-z]{13}")
FOLDER_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
FILE_FLAGS = os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC
POLL = 0.2
GATE_POLL = 0.02
QUESTION_POLL = 0.05
QUESTION_LIMIT = 30
STOPS = {signal.SIGINT, signal.SIGTERM, signal.SIGHUP}


class Keep(Exception):
    """Why an output stays where it is."""


class Gone(Keep):
    """Nothing at the recorded path can be released any more."""


class Stopped(Exception):
    """A blocked signal is pending, or the time to mark a folder is up."""


@dataclass
class Part:
    """One entry Cargo wrote, by its folder below the output and its name."""
    parent: tuple
    name: str
    files: dict = field(default_factory=dict)


@dataclass
class Plan:
    """What a release would remove, and what it would leave."""
    parts: list = field(default_factory=list)
    kept: list = field(default_factory=list)
    locks: list = field(default_factory=list)

    def files(self):
        """Every file, once, with all the names it has in this plan."""
        found = {}
        for part in self.parts:
            for key, (info, names) in part.files.items():
                found[key] = (info, [*found.get(key, (info, []))[1], *names])
        return found

    def allocated(self):
        """The bytes these entries hold, each file counted once."""
        return sum(info.st_blocks * 512 for info, _ in self.files().values())

    def linked(self):
        """The bytes of files that also have a name outside these entries."""
        return sum(info.st_blocks * 512 for info, names in self.files().values()
                   if not stat.S_ISDIR(info.st_mode) and info.st_nlink > len(names))


def _go_on(until=None):
    if STOPS & signal.sigpending() or (until is not None and time.monotonic() >= until):
        raise Stopped


def _say(text):
    print(f"outputs: {text}", file=sys.stderr, flush=True)


def _open_folder(path):
    """Open an absolute folder without following a link in any part of it."""
    path = Path(path)
    if not path.is_absolute() or ".." in path.parts:
        raise Keep("its path is not absolute")
    handle = os.open("/", FOLDER_FLAGS)
    try:
        for name in path.parts[1:]:
            below = os.open(name, FOLDER_FLAGS, dir_fd=handle)
            os.close(handle)
            handle = below
    except BaseException:
        os.close(handle)
        raise
    return handle


@contextlib.contextmanager
def _folder(path, parent=None):
    handle = _open_folder(path) if parent is None else os.open(path, FOLDER_FLAGS, dir_fd=parent)
    try:
        yield handle
    finally:
        os.close(handle)


def _is_ours(info):
    return info.st_uid == os.getuid()


def _inode(path):
    try:
        return os.stat(path).st_ino
    except OSError:
        return None


class Records:
    """The marks this person's builds made, one small file each."""

    def __init__(self, folder=None):
        chosen = folder or os.environ.get(FOLDER_SETTING)
        if not chosen:
            chosen = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "crowbaros/build-outputs"
        self.folder = Path(chosen).absolute()
        self.folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        info = self.folder.lstat()
        if not stat.S_ISDIR(info.st_mode) or not _is_ours(info) or info.st_mode & 0o077:
            raise PermissionError("the folder of output records is not a private folder of this user")

    @contextlib.contextmanager
    def gate(self, go_on=lambda: None):
        """Hold the records. While another process does, `go_on` may raise to give up."""
        with open(self.folder / "gate", "a") as gate:
            while True:
                with contextlib.suppress(BlockingIOError):
                    fcntl.flock(gate, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                go_on()
                time.sleep(GATE_POLL)
            yield

    def path(self, identifier):
        return self.folder / f"{identifier}.json"

    def read(self, identifier):
        """One record, or None when it is absent or not one of ours."""
        try:
            handle = os.open(self.path(identifier), os.O_RDONLY | FILE_FLAGS)
        except OSError:
            return None
        with os.fdopen(handle, "rb") as file:
            record = _parse(file)
        return record if record and record["id"] == identifier else None

    def all(self):
        names = sorted(path.stem for path in self.folder.glob("*.json") if IDENTIFIER.fullmatch(path.stem))
        return [record for name in names if (record := self.read(name))]

    def write(self, record):
        new = self.folder / f"{record['id']}.new"
        new.write_text(json.dumps(record))
        os.replace(new, self.path(record["id"]))

    def forget(self, identifier):
        self.path(identifier).unlink(missing_ok=True)


def _parse(file):
    info = os.fstat(file.fileno())
    if not stat.S_ISREG(info.st_mode) or not _is_ours(info) or info.st_nlink != 1:
        return None
    try:
        record = json.loads(file.read(1 << 16))
    except ValueError:
        return None
    if not isinstance(record, dict) or set(record) != FIELDS or record["version"] != 2:
        return None
    texts = all(isinstance(record[name], str) for name in ("id", "kind", "folder", "checkout"))
    numbers = all(type(record[name]) is int for name in ("inode", "checkout_inode"))
    products = isinstance(record["products"], list) and all(isinstance(name, str) for name in record["products"])
    if not (texts and numbers and products) or type(record["shared"]) is not bool or not IDENTIFIER.fullmatch(record["id"]):
        return None
    return record


def _question(words):
    """The `cargo metadata` command that sees the settings `words` does, and its own target folder."""
    if Path(words[0]).name != "cargo":
        return None
    words = [str(word) for word in words]
    words = words[:words.index("--")] if "--" in words else words
    toolchain = [word for word in words[1:2] if word.startswith("+")]
    rest = words[1 + len(toolchain):]
    asked, target, action, others = [], None, None, set()
    while rest:
        word = rest.pop(0)
        name, equals, value = word.partition("=")
        if name in ("--manifest-path", "--config", "--target-dir"):
            value = value if equals else (rest.pop(0) if rest else "")
            if name == "--target-dir":
                target = value
            else:
                asked += [name, value]
        elif word.startswith(("-C", "-Z")) or name in ("--lockfile-path", "--artifact-dir"):
            return None
        elif ONLY_SAYS.fullmatch(word):
            return None
        elif TAKES_VALUE.fullmatch(word):
            if rest and not rest[0].startswith("-"):
                rest.pop(0)
        elif word.startswith("-"):
            continue
        elif action is None:
            action = word
        elif action in ("r", "run"):
            break
        else:
            others.add(word)
    if action not in BUILDS or (action == "nextest" and not others & NEXTEST_BUILDS):
        return None
    return [words[0], *toolchain, "metadata", "--no-deps", "--offline", "--format-version", "1", *asked], target


def _ask(command, env, until):
    """What a command prints, or None when it fails. A pending signal or `until` ends it."""
    ends = time.monotonic() + QUESTION_LIMIT
    with subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, text=True, process_group=0) as asked:
        try:
            while True:
                try:
                    answer, _ = asked.communicate(timeout=QUESTION_POLL)
                    return None if asked.returncode else answer
                except subprocess.TimeoutExpired:
                    _go_on(until)
                    if time.monotonic() >= ends:
                        raise
        except BaseException:
            if asked.returncode is None:
                os.killpg(asked.pid, signal.SIGKILL)
            raise


def _files_of(target):
    """The names below a profile that Cargo can give one target's finished files, without a hash."""
    if {"custom-build", "test", "bench"} & set(target["kind"]):
        return set()
    name, crate = target["name"], target["name"].replace("-", "_")
    is_example = "example" in target["kind"]
    files = {f"lib{crate}{end}" for kind in target["crate_types"] for end in LIBRARIES.get(kind, ())}
    if "bin" in target["crate_types"]:
        files.add(name)
    return {f"examples/{file}" for file in files} if is_example else files


def locate(words, until=None):
    """The checkout a Cargo command builds, the folders Cargo says it will write, and its products' names."""
    question = _question(words)
    if question is None:
        return None
    command, target = question
    env = dict(os.environ, CARGO_TARGET_DIR=target) if target else None
    answer = _ask(command, env, until)
    if answer is None:
        return None
    found = json.loads(answer)
    folders = {}
    for kind, name in (("target", "target_directory"), ("intermediate", "build_directory")):
        if found.get(name):
            folders.setdefault(Path(found[name]).resolve(), kind)
    outer = {folder: kind for folder, kind in folders.items() if not set(folder.parents) & set(folders)}
    products = {name for package in found["packages"] for target in package["targets"] for name in _files_of(target)}
    workspace = Path(found["workspace_root"]).resolve()
    checkout = next((place for place in (workspace, *workspace.parents) if (place / ".git").exists()), workspace)
    return checkout, outer, products


@contextlib.contextmanager
def hold(words, until=None):
    """Mark the folders a command creates, and keep a release away while it runs.

    A folder that already holds something without a mark stays unmarked, and a
    folder still empty afterwards loses its mark. A failure to record never
    stops the build. A caller blocks signals. Once one is pending, or the
    clock reaches `until`, this stops waiting and the caller must not start
    the command."""
    records, marks = None, []
    try:
        if os.environ.get("GITHUB_ACTIONS") != "true" and os.environ.get(SETTING) != "off":
            try:
                _go_on(until)
                if place := locate(words, until):
                    checkout, folders, products = place
                    records = Records()
                    for folder, kind in sorted(folders.items()):
                        if mark := claim(records, folder, kind, checkout, products, until):
                            marks.append((folder, mark))
            except Stopped:
                pass
            except (OSError, ValueError, KeyError, RuntimeError, Keep, subprocess.SubprocessError) as error:
                _say(f"this build's folders are not recorded: {getattr(error, 'strerror', None) or error}")
        yield
    finally:
        for folder, mark in marks:
            _let_go(records, folder, mark)


def _let_go(records, folder, mark):
    """Close a mark, and remove it when nothing was built and no other build holds it.

    This never waits for the records, so an interrupted command ends at once."""
    with mark, contextlib.suppress(OSError, Keep), _folder(folder) as handle:
        if _is_bare(handle):
            fcntl.flock(mark, fcntl.LOCK_EX | fcntl.LOCK_NB)
            mark.seek(0)
            record = _parse(mark)
            there = os.stat(MARKER, dir_fd=handle, follow_symlinks=False)
            if record and os.path.samestat(there, os.fstat(mark.fileno())) and _is_bare(handle):
                _unmark(records, record, handle)


def _is_bare(handle):
    return set(os.listdir(handle)) <= {MARKER, TAG}


def _unmark(records, record, handle):
    for name in (TAG, MARKER):
        with contextlib.suppress(FileNotFoundError):
            os.unlink(name, dir_fd=handle)
    records.forget(record["id"])


def claim(records, folder, kind, checkout, products=(), until=None):
    """Mark a new or empty folder, and return its mark, locked for a build.

    Raises `Stopped` instead of waiting on once a blocked signal is pending or
    the clock reaches `until`."""
    told = False
    while True:
        _go_on(until)
        with records.gate(lambda: _go_on(until)):
            Path(folder).mkdir(parents=True, exist_ok=True)
            with _folder(folder) as handle:
                mark = _claim_once(records, handle, folder, kind, checkout, products)
        if mark is not False:
            return mark
        if not told:
            _say("waiting for a release of this folder to finish")
            told = True
        time.sleep(POLL)


def _claim_once(records, handle, folder, kind, checkout, products):
    identity = {"folder": str(folder), "inode": os.fstat(handle).st_ino,
                "checkout": str(checkout), "checkout_inode": _inode(checkout)}
    try:
        file = os.fdopen(os.open(MARKER, os.O_RDWR | FILE_FLAGS, dir_fd=handle), "r+b")
    except FileNotFoundError:
        if os.listdir(handle):
            return None
        for old in records.all():
            if old["folder"] == str(folder):
                records.forget(old["id"])
        record = {"version": 2, "id": secrets.token_hex(6), "kind": kind, **identity,
                  "products": sorted(products), "shared": False}
        file = os.fdopen(os.open(MARKER, os.O_RDWR | os.O_CREAT | os.O_EXCL | FILE_FLAGS, 0o600, dir_fd=handle), "r+b")
        fcntl.flock(file, fcntl.LOCK_SH)
        _rewrite(file, record)
        records.write(record)
        with os.fdopen(os.open(TAG, os.O_WRONLY | os.O_CREAT | os.O_EXCL | FILE_FLAGS, 0o644, dir_fd=handle), "wb") as tag:
            tag.write(TAG_TEXT)
        return file
    try:
        fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        file.close()
        return False
    if not os.fstat(file.fileno()).st_nlink:
        file.close()
        return False
    record = _parse(file)
    if record and not record["shared"] and any(record[name] != value for name, value in identity.items()):
        record["shared"] = True
        _rewrite(file, record)
    if record and not record["shared"]:
        new = set(products) - set(record["products"])
        if new:
            record["products"] = sorted({*record["products"], *new})
            _rewrite(file, record)
        if new or records.read(record["id"]) is None:
            records.write(record)
    if record:
        os.utime(file.fileno())
    return file


def _rewrite(file, record):
    file.seek(0)
    file.truncate()
    file.write(json.dumps(record).encode())
    file.flush()


def _entries(handle):
    with os.scandir(handle) as entries:
        return sorted((entry.name, entry.stat(follow_symlinks=False)) for entry in entries)


def _is_cargo_lock(name, info):
    return bool(CARGO_LOCK.fullmatch(name)) and stat.S_ISREG(info.st_mode)


def _is_profile(handle):
    return any(_is_cargo_lock(name, info) for name, info in _entries(handle))


def _products(folder, names, is_target):
    """The dependency lists among `names` that name a target's files in this folder, and those files."""
    found = set()
    for name in names:
        if name.endswith(".d"):
            with os.fdopen(os.open(name, os.O_RDONLY | FILE_FLAGS, dir_fd=folder), "rb") as file:
                rules = [line.split(b": ")[0] for line in file if b": " in line]
            made = {Path(os.fsdecode(rule.replace(b"\\ ", b" "))) for rule in rules if rule.startswith(b"/")}
            made = {path for path in made if path.name.split(".")[0] == name[:-2] and is_target(path.name)}
            if made := {path.name for path in made if _is_at(path.parent, folder)}:
                found |= {name, *made}
    return found


def _is_at(path, handle):
    try:
        return os.path.samestat(os.stat(path), os.fstat(handle))
    except OSError:
        return False


def _is_built(parent, name):
    """Whether a folder with a name Cargo uses holds an entry named with one of Cargo's hashes."""
    hashed = HASHED_SESSIONS if name == "incremental" else HASHED
    with _folder(name, parent) as handle:
        for below, info in _entries(handle):
            if hashed.fullmatch(below):
                return True
            if name == "build" and stat.S_ISDIR(info.st_mode):
                with _folder(below, handle) as package:
                    if any(HASH.fullmatch(unit) for unit in os.listdir(package)):
                        return True
    return False


def _is_empty(parent, name, info):
    """Whether an entry is a folder with nothing but such folders in it."""
    if not stat.S_ISDIR(info.st_mode):
        return False
    with _folder(name, parent) as handle:
        return all(_is_empty(handle, *entry) for entry in _entries(handle))


def _mount(handle):
    """The mount an open folder is on. A folder mounted from the same filesystem has the same device."""
    for line in Path(f"/proc/self/fdinfo/{handle}").read_text().splitlines():
        if line.startswith("mnt_id:"):
            return int(line.split()[1])
    raise Keep("its mount is unknown")


def _refuse_another(handle):
    if {MARKER, ".git"} & set(os.listdir(handle)):
        raise Keep("it holds a checkout or another build's output")


def _refuse_foreign(handle, parent, mount):
    info = os.fstat(handle)
    if not _is_ours(info):
        raise Keep("someone else owns part of it")
    if _mount(handle) != mount or info.st_dev != os.fstat(parent).st_dev:
        raise Keep("another folder is mounted in it")


def _measure(parent, name, mount):
    """Every file below an entry. Raises `Keep` for anything Cargo would not have put there."""
    info = os.stat(name, dir_fd=parent, follow_symlinks=False)
    if not _is_ours(info):
        raise Keep("someone else owns part of it")
    files = {(info.st_dev, info.st_ino): (info, [name])}
    if not stat.S_ISDIR(info.st_mode):
        return files
    with _folder(name, parent) as handle:
        _refuse_foreign(handle, parent, mount)
        _refuse_another(handle)
        for below, _ in _entries(handle):
            for key, (detail, names) in _measure(handle, below, mount).items():
                files.setdefault(key, (detail, []))[1].extend(names)
    return files


def _is_as_before(before, now):
    """Whether everything measured now was there before, with the same size and modification time."""
    return all(key in before and (info.st_size, info.st_mtime_ns) == (before[key][0].st_size, before[key][0].st_mtime_ns)
               for key, (info, _) in now.items())


def _survey(handle, record):
    """Sort an output's entries into what Cargo wrote and what stays."""
    mount = _mount(handle)
    plan = Plan()

    def add(parent, folder, name, wanted):
        label = "/".join((*parent, name))
        if not wanted:
            plan.kept.append((label, "it is not known to be Cargo's"))
            return
        try:
            plan.parts.append(Part(parent, name, _measure(folder, name, mount)))
        except Keep as reason:
            plan.kept.append((label, str(reason)))

    def is_another(folder, *label):
        try:
            _refuse_foreign(folder, handle, mount)
            _refuse_another(folder)
        except Keep as reason:
            plan.kept.append(("/".join(label), str(reason)))
            return True
        return False

    def profile(parent, folder, folders=CARGO_FOLDERS):
        entries = _entries(folder)

        def is_target(name):
            if folders:
                return name in record["products"]
            if (crate := UNIT.sub("", name)) == name:
                return f"examples/{name}" in record["products"]
            return f"examples/{crate}" in {product.replace("-", "_") for product in record["products"]}

        listed = _products(folder, {name for name, info in entries if stat.S_ISREG(info.st_mode)}, is_target)
        unlisted = []
        for name, info in entries:
            if _is_empty(folder, name, info):
                add(parent, folder, name, True)
            elif stat.S_ISDIR(info.st_mode) and name == "examples" and folders:
                with _folder(name, folder) as below:
                    if not is_another(below, *parent, name):
                        profile((*parent, name), below, ())
            elif stat.S_ISDIR(info.st_mode):
                add(parent, folder, name, name in folders and _is_built(folder, name))
            elif stat.S_ISREG(info.st_mode) and is_target(name) and name not in listed:
                unlisted.append((name, info))
            else:
                add(parent, folder, name, name in listed or _is_cargo_lock(name, info))
        made = {key for part in plan.parts for key in part.files}
        for name, info in unlisted:
            add(parent, folder, name, (info.st_dev, info.st_ino) in made)

    for name, info in _entries(handle):
        if name in (MARKER, TAG):
            continue
        if not stat.S_ISDIR(info.st_mode):
            add((), handle, name, name in CARGO_FILES and stat.S_ISREG(info.st_mode))
        elif name == TRASH + record["id"]:
            plan.parts.append(Part((), name, _measure(handle, name, mount)))
        else:
            with _folder(name, handle) as folder:
                if is_another(folder, name):
                    continue
                if _is_profile(folder):
                    profile((name,), folder)
                    continue
                triple, others = False, []
                for inner, detail in _entries(folder):
                    if stat.S_ISDIR(detail.st_mode):
                        with _folder(inner, folder) as profile_folder:
                            if is_another(profile_folder, name, inner):
                                continue
                            if _is_profile(profile_folder):
                                triple = True
                                profile((name, inner), profile_folder)
                                continue
                    others.append((inner, detail))
                if not triple:
                    add((), handle, name, _is_empty(handle, name, info))
                    continue
                for inner, detail in others:
                    is_tag = inner == TAG and stat.S_ISREG(detail.st_mode)
                    add((name,), folder, inner, is_tag or _is_empty(folder, inner, detail))
    return plan


def _take_cargo_locks(handle, plan):
    for part in plan.parts:
        if CARGO_LOCK.fullmatch(part.name):
            with _below(handle, part.parent) as folder:
                lock = os.open(part.name, os.O_RDWR | FILE_FLAGS, dir_fd=folder)
            plan.locks.append(lock)
            _lock_or_keep(lock, "Cargo is using it")


def _lock_or_keep(handle, reason):
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        raise Keep(reason) from None


@contextlib.contextmanager
def _below(handle, parts):
    current = os.dup(handle)
    try:
        for name in parts:
            following = os.open(name, FOLDER_FLAGS, dir_fd=current)
            os.close(current)
            current = following
        yield current
    finally:
        os.close(current)


def user_of(folder, handle, files, proc=Path("/proc")):
    """The name of a process that runs from, stands in or has open any of these files, or None.

    A program in a container has another path for the same file, so files are
    known by their inode. A mapped file is known by its inode and name, since
    the device `maps` prints differs from the one `stat` gives on Btrfs."""
    info = os.fstat(handle)
    known = {*files, (info.st_dev, info.st_ino)}
    mapped = {(inode, name) for (_, inode), (_, names) in files.items() for name in names}
    for process in proc.iterdir():
        if not process.name.isdigit() or int(process.name) == os.getpid():
            continue
        with contextlib.suppress(OSError, IndexError):
            if _uses(process, str(folder), known, mapped):
                return (process / "comm").read_text().strip() or "a program"
    return None


def _uses(process, folder, known, mapped):
    links = [process / "exe", process / "cwd", process / "root"]
    with contextlib.suppress(OSError):
        links += (process / "fd").iterdir()
    for link in links:
        with contextlib.suppress(OSError):
            info = os.stat(link)
            if (info.st_dev, info.st_ino) in known:
                return True
            path = os.readlink(link)
            if path == folder or path.startswith(folder + "/"):
                return True
    with contextlib.suppress(OSError):
        for line in (process / "maps").read_bytes().splitlines():
            fields = line.split(None, 5)
            if len(fields) == 6 and fields[5].startswith(b"/"):
                path = os.fsdecode(fields[5]).removesuffix(" (deleted)")
                if (int(fields[4]), Path(path).name) in mapped or path.startswith(folder + "/"):
                    return True
    return False


def _reserved(checkout):
    """Whether work in this checkout holds or waits for a reservation of `capacity.py`."""
    import capacity
    ledger = capacity.Ledger(capacity.state_folder())
    with ledger.gate():
        places = [Path(entry["place"]) for entry in ledger.entries()]
    checkout = Path(checkout)
    return any(place == checkout or place in checkout.parents or checkout in place.parents for place in places)


@contextlib.contextmanager
def examine(records, identifier):
    """Open and lock a named output, check that it is still its owner's and idle, and plan its release."""
    with contextlib.ExitStack() as stack:
        record = records.read(identifier)
        if record is None:
            raise Keep("no build recorded it")
        folder = record["folder"]
        try:
            handle = stack.enter_context(_folder(folder))
        except FileNotFoundError:
            raise Gone("it is no longer there") from None
        except OSError as error:
            blocked = error.errno in (errno.ELOOP, errno.ENOTDIR)
            raise Keep("a link is in its path" if blocked else error.strerror) from None
        try:
            mark = stack.enter_context(os.fdopen(os.open(MARKER, os.O_RDWR | FILE_FLAGS, dir_fd=handle), "r+b"))
        except FileNotFoundError:
            raise Gone("its mark is gone, and what is there now stays") from None
        except OSError:
            raise Keep("its mark is gone") from None
        info = os.fstat(handle)
        if not _is_ours(info) or info.st_ino != record["inode"]:
            raise Keep("another folder is there now")
        _lock_or_keep(mark, "a build is using it")
        marked = _parse(mark)
        if marked and marked["shared"]:
            raise Keep("more than one checkout has used it, or it was moved")
        if marked != record:
            raise Keep("its mark does not match its record")
        if _reserved(record["checkout"]):
            raise Keep("its checkout has work running or waiting")
        plan = _survey(handle, record)
        stack.callback(lambda: [os.close(lock) for lock in plan.locks])
        _take_cargo_locks(handle, plan)
        if user := user_of(folder, handle, plan.files()):
            raise Keep(f"{user} is using it")
        yield record, handle, plan


def release(records, identifier, remove=False, before_delete=lambda: None):
    """Return the plan for one named output, carried out when `remove` is true."""
    with examine(records, identifier) as (record, handle, plan):
        if remove:
            _set_aside(record, handle, plan)
            before_delete()
            _delete(handle, TRASH + record["id"], _mount(handle))
            _finish(records, record, handle, plan)
        return plan


def _set_aside(record, handle, plan):
    """Move what goes into one folder, and put it all back if something uses or changed it.

    Dependency lists move after the files they prove, so the next release can
    finish one that stopped anywhere. Cargo's locks stay until all is settled,
    so a build that starts meanwhile waits for them. Once they move, nothing is
    put back."""
    trash = TRASH + record["id"]
    with contextlib.suppress(FileExistsError):
        os.mkdir(trash, 0o700, dir_fd=handle)
    moved, locks = [], []
    with _folder(trash, handle) as aside:

        def move(part):
            name = secrets.token_hex(8)
            with _below(handle, part.parent) as folder:
                os.rename(part.name, name, src_dir_fd=folder, dst_dir_fd=aside)
            moved.append((part, name))

        try:
            for part in sorted(plan.parts, key=lambda part: part.name.endswith(".d")):
                if CARGO_LOCK.fullmatch(part.name):
                    locks.append(part)
                elif part.name != trash:
                    move(part)
            if user := user_of(record["folder"], handle, plan.files()):
                raise Keep(f"{user} started using it")
            now = _measure(handle, trash, _mount(handle))
            del now[(os.fstat(aside).st_dev, os.fstat(aside).st_ino)]
            if not _is_as_before({key: found for part in plan.parts for key, found in part.files.items()}, now):
                raise Keep("something was written to it meanwhile")
        except BaseException:
            for part, name in reversed(moved):
                _put_back(handle, aside, part, name)
            with contextlib.suppress(OSError):
                os.rmdir(trash, dir_fd=handle)
            raise
        for part in locks:
            move(part)


def _put_back(handle, aside, part, name):
    with contextlib.suppress(OSError), _below(handle, part.parent) as folder:
        try:
            os.stat(part.name, dir_fd=folder, follow_symlinks=False)
        except FileNotFoundError:
            os.rename(name, part.name, src_dir_fd=aside, dst_dir_fd=folder)


def _delete(parent, name, mount):
    """Delete a folder's contents and the folder, through handles that follow no link."""
    with _folder(name, parent) as handle:
        info = os.fstat(handle)
        if _mount(handle) != mount or info.st_dev != os.fstat(parent).st_dev or not _is_ours(info):
            raise Keep("another mount or owner is in it")
        os.fchmod(handle, 0o700)
        for below, detail in _entries(handle):
            if stat.S_ISDIR(detail.st_mode):
                _delete(handle, below, mount)
            else:
                os.unlink(below, dir_fd=handle)
    os.rmdir(name, dir_fd=parent)


def _finish(records, record, handle, plan):
    """Remove folders that are now empty, and the marks with the last of them."""
    for parent in sorted({part.parent for part in plan.parts if part.parent}, key=len, reverse=True):
        for depth in range(len(parent), 0, -1):
            with contextlib.suppress(OSError), _below(handle, parent[:depth - 1]) as folder:
                os.rmdir(parent[depth - 1], dir_fd=folder)
    with records.gate():
        if _is_bare(handle):
            _unmark(records, record, handle)
            folder = Path(record["folder"])
            with contextlib.suppress(OSError), _folder(folder.parent) as parent:
                os.rmdir(folder.name, dir_fd=parent)


def _gib(size):
    return f"{size / (1 << 30):.2f} GiB"


def show(records):
    """Print every recorded output, by the checkout that made it.

    The record of an output that went away with the checkout around it goes too."""
    with records.gate():
        for record in records.all():
            checkout = Path(record["checkout"])
            if checkout in Path(record["folder"]).parents and not checkout.exists():
                records.forget(record["id"])
        found = records.all()
    for record in sorted(found, key=lambda entry: (entry["checkout"], entry["kind"])):
        try:
            built = os.stat(Path(record["folder"]) / MARKER, follow_symlinks=False).st_mtime
            when = time.strftime("last built %Y-%m-%d %H:%M", time.localtime(built))
        except OSError:
            when = "not found"
        gone = "" if _inode(record["checkout"]) == record["checkout_inode"] else ", which is gone or replaced"
        print(f"{record['id']}  {record['kind']}  {record['folder']}\n"
              f"              made by {record['checkout']}{gone}, {when}")
    if not found:
        print("no build outputs are recorded")


def release_all(records, identifiers, remove):
    """Release each named output, print what happened, and return the exit code."""
    failed = offered = False
    for identifier in dict.fromkeys(identifiers):
        try:
            plan = release(records, identifier, remove)
        except Gone as reason:
            if remove:
                records.forget(identifier)
            print(f"{identifier}: {reason}" + (", so its record is removed" if remove else ""))
            continue
        except (Keep, OSError) as reason:
            print(f"{identifier}: kept, {getattr(reason, 'strerror', None) or reason}")
            failed = True
            continue
        offered = offered or not remove
        shared = f", {_gib(plan.linked())} of it in files with another name elsewhere" if plan.linked() else ""
        print(f"{identifier}: {'removed' if remove else 'would remove'} "
              f"{len(plan.parts)} entries holding {_gib(plan.allocated())}{shared}")
        for name, reason in plan.kept:
            print(f"  keeps {name}: {reason}")
    if offered:
        print("Nothing was removed. Add --remove to remove it. Copies that share disk space free less.")
    return 1 if failed else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description="List and release the Cargo outputs that builds recorded.")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("list", help="show each recorded output and the checkout that made it")
    releaser = actions.add_parser("release", help="say what releasing the named outputs would remove")
    releaser.add_argument("id", nargs="+", help="an ID that `list` shows")
    releaser.add_argument("--remove", action="store_true", help="remove it")
    args = parser.parse_args(argv)
    try:
        records = Records()
    except (OSError, RuntimeError) as error:
        _say(getattr(error, "strerror", None) or error)
        return 1
    if args.action == "list":
        show(records)
        return 0
    return release_all(records, args.id, args.remove)


if __name__ == "__main__":
    sys.exit(main())
