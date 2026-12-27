#!/usr/bin/env python3
"""Share this machine's processors and memory between checkouts.

`capacity.py run -- <command>` waits for room, tells Cargo how many jobs it may
start, and gives the room back when the command ends. `capacity.py status`
shows who holds room and who is waiting. Requests start in the order they came,
apart from guests, which wait only for memory and for another guest of the same
checkout. A request is a locked file, so the kernel frees it when its owner
dies, and a command that outlives its owner keeps it until the command ends.
"""
import argparse
import contextlib
from dataclasses import dataclass, replace
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import stat
import sys
import time

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import scratch

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
GIB = 1 << 30
GUEST_MEMORY = (json.loads((HERE / "config.json").read_text())["memory_mib"] << 20) + GIB // 2
HELD = "CROWBAR_CAPACITY_HELD"
JOB_SETTINGS = ("CARGO_BUILD_JOBS", "NEXTEST_TEST_THREADS", "RUST_TEST_THREADS")
STALLED_PERCENT = 10
OUTSIDE_GRACE = 60
REPEAT_NOTICE = 60
POLL = 0.5
GAVE_UP = 75
FROM_KERNEL = 0x80
SAME_CHECKOUT = "this checkout already runs a guest"
REQUEST = re.compile(r"[0-9]{12,}-[0-9]+\.request")


@dataclass(frozen=True)
class Need:
    """Memory a kind of work takes: a fixed part, and a part for each job."""
    fixed: int
    each: int


NEEDS = {"build": Need(2 * GIB, 3 * GIB // 4), "test": Need(2 * GIB, 3 * GIB // 4),
         "proof": Need(GIB, 3 * GIB // 2), "guest": Need(GUEST_MEMORY, 0)}


@dataclass(frozen=True)
class Limits:
    """What this process may use. `None` is a reading that could not be taken."""
    cpus: int
    memory_free: int | None
    memory_stalled: float | None


@dataclass(frozen=True)
class Answer:
    """`jobs` to start with, or why the request waits.

    `outside` says nothing that holds a reservation is in the way."""
    jobs: int | None
    memory: int = 0
    reason: str = ""
    outside: bool = False


class GaveUp(Exception):
    """The request waited as long as it was allowed to."""


def _number(path):
    try:
        text = path.read_text().split()[0]
        return int(text) if text != "max" else None
    except (OSError, ValueError, IndexError):
        return None


def _cgroups(proc, cgroup):
    try:
        lines = (proc / "self/cgroup").read_text().splitlines()
    except OSError:
        return
    own = next((line[3:] for line in lines if line.startswith("0::")), None)
    if own is None:
        return
    folder = cgroup / own.lstrip("/")
    while True:
        yield folder
        if folder == cgroup or cgroup not in folder.parents:
            return
        folder = folder.parent


def _cgroup_memory_free(folder):
    limits = [value for name in ("memory.max", "memory.high")
              if (value := _number(folder / name)) is not None]
    used = _number(folder / "memory.current")
    if not limits or used is None:
        return None
    reclaimable = 0
    with contextlib.suppress(OSError, ValueError):
        for line in (folder / "memory.stat").read_text().splitlines():
            if line.startswith("inactive_file "):
                reclaimable = int(line.split()[1])
    return max(0, min(limits) - used + reclaimable)


def _cgroup_cpus(folder):
    try:
        quota, period = (folder / "cpu.max").read_text().split()
        return None if quota == "max" else max(1, int(quota) // int(period))
    except (OSError, ValueError, ZeroDivisionError):
        return None


def _memory_available(proc):
    with contextlib.suppress(OSError, ValueError, IndexError):
        for line in (proc / "meminfo").read_text().splitlines():
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) << 10
    return None


def _memory_stalled(proc):
    with contextlib.suppress(OSError, ValueError, IndexError):
        for line in (proc / "pressure/memory").read_text().splitlines():
            if line.startswith("full "):
                return float(line.split("avg10=")[1].split()[0])
    return None


def read_limits(proc=Path("/proc"), cgroup=Path("/sys/fs/cgroup"), affinity=None):
    """Read the processors and memory this process may use."""
    cpus = [affinity or len(os.sched_getaffinity(0))]
    memory = [_memory_available(proc)]
    for folder in _cgroups(proc, cgroup):
        cpus.append(_cgroup_cpus(folder))
        memory.append(_cgroup_memory_free(folder))
    return Limits(min(value for value in cpus if value is not None),
                  min((value for value in memory if value is not None), default=None),
                  _memory_stalled(proc))


def share(cpus):
    """The fewest jobs a build that can wait is started with."""
    return max(1, cpus // 4)


def _gib(size):
    return f"{max(0, size) / GIB:.1f} GiB"


def _holders(entries):
    return ", ".join(f"{entry['kind']} in {entry['name']}" for entry in entries)


def decide(kind, place, explicit, limits, active, memory=None):
    """Answer one request, given the other reservations that are active.

    The first build may use every processor. A quarter more jobs than there are
    processors are allowed in all, so a second one can start beside it."""
    guests = [entry for entry in active if entry["kind"] == "guest"]
    work = [entry for entry in active if entry["kind"] != "guest"]
    free = limits.memory_free
    if free is not None:
        free -= sum(max(0, entry["memory"] - entry["used"]) for entry in active)
    if kind == "guest":
        need = NEEDS[kind].fixed if memory is None else memory
        same = [entry for entry in guests if entry["place"] == place]
        if same:
            return Answer(None, need, SAME_CHECKOUT)
        if free is not None and free < need:
            return Answer(None, need, f"a guest needs {_gib(need)} and {_gib(free)} is free", not active)
        return Answer(0, need)

    least = explicit or share(limits.cpus)
    room = limits.cpus + share(limits.cpus) - sum(entry["jobs"] for entry in work)
    if work and room < least:
        return Answer(None, 0, f"{_holders(work)} hold the processors")
    jobs = explicit or min(limits.cpus, room)
    if free is not None and not guests:
        free -= GUEST_MEMORY
    stalled = limits.memory_stalled is not None and limits.memory_stalled >= STALLED_PERCENT
    needs = NEEDS[kind]

    def takes(count):
        return needs.fixed + needs.each * count if memory is None else memory

    if free is not None and memory is None and not explicit:
        fewest = least if work else 1
        jobs = min(jobs, max(fewest, (free - needs.fixed) // needs.each))
    if stalled:
        return Answer(None, takes(least), "the machine is stalling for memory", not active)
    if free is not None and free < takes(jobs):
        reason = f"it needs {_gib(takes(jobs))} and {_gib(free)} is free"
        if not guests:
            reason += " beside the room kept for a guest"
        return Answer(None, takes(jobs), reason, not active)
    return Answer(jobs, takes(jobs))


def processes(proc=Path("/proc")):
    """Map each process to its parent, start time and resident bytes."""
    found = {}
    page = os.sysconf("SC_PAGE_SIZE")
    for folder in proc.iterdir():
        if folder.name.isdigit():
            with contextlib.suppress(OSError, ValueError, IndexError):
                fields = (folder / "stat").read_text().rsplit(")", 1)[1].split()
                if fields[0] not in ("Z", "X"):
                    found[int(folder.name)] = (int(fields[1]), int(fields[19]), int(fields[21]) * page)
    return found


def _tree_bytes(table, roots):
    children = {}
    for pid, (parent, _, _) in table.items():
        children.setdefault(parent, []).append(pid)
    seen, waiting = set(), list(roots)
    while waiting:
        pid = waiting.pop()
        if pid in table and pid not in seen:
            seen.add(pid)
            waiting += children.get(pid, [])
    return sum(table[pid][2] for pid in seen)


def state_folder():
    """The private folder every checkout of this user shares."""
    chosen = os.environ.get("CROWBAR_CAPACITY_DIR")
    runtime = Path(f"/run/user/{os.getuid()}")
    if chosen:
        folder = Path(chosen)
    elif runtime.is_dir() and os.access(runtime, os.W_OK):
        folder = runtime / "crowbaros-capacity"
    else:
        folder = Path(f"/tmp/crowbaros-capacity-{os.getuid()}")
    with contextlib.suppress(FileExistsError):
        folder.mkdir(mode=0o700)
    info = folder.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise PermissionError("the reservation folder is not a private folder of this user")
    return folder


class Ledger:
    """The requests of every checkout, one locked file each."""

    def __init__(self, folder):
        self.folder = Path(folder)

    @contextlib.contextmanager
    def gate(self):
        with open(self.folder / "gate", "a") as gate:
            fcntl.flock(gate, fcntl.LOCK_EX)
            yield

    def requests(self):
        return sorted(path for path in self.folder.iterdir() if REQUEST.fullmatch(path.name))

    def entries(self):
        """Every live request, oldest first. Call it inside `gate`."""
        table = processes()
        live = []
        for path in self.requests():
            with path.open() as file:
                try:
                    fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    owned = False
                except BlockingIOError:
                    owned = True
                try:
                    entry = json.load(file)
                except ValueError:
                    entry = None
                roots = [entry["owner"]] if entry and owned else []
                for pid, started in entry["children"] if entry else ():
                    if table.get(pid, (0, None, 0))[1] == started:
                        roots.append(pid)
                if not roots:
                    path.unlink(missing_ok=True)
                    continue
            entry["id"] = path.name
            entry["used"] = _tree_bytes(table, roots)
            live.append(entry)
        return live

    def add(self, entry):
        with self.gate():
            taken = [int(path.name.split("-")[0]) for path in self.requests()]
            path = self.folder / f"{max(taken, default=0) + 1:012d}-{os.getpid()}.request"
            file = path.open("x+")
            fcntl.flock(file, fcntl.LOCK_EX)
            self.write(file, entry)
        return path, file

    @staticmethod
    def write(file, entry):
        file.seek(0)
        file.truncate()
        json.dump(entry, file)
        file.flush()


class Reservation:
    """Room for one piece of work. Leaving it as a context gives it back."""

    def __init__(self, jobs=None, ledger=None, path=None, file=None):
        self.jobs = jobs
        self.id = path.name if path else None
        self._ledger, self._path, self._file = ledger, path, file

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.release()

    def environment(self, environ=None):
        """The environment for the work. Test settings that are already there stay."""
        env = dict(os.environ if environ is None else environ)
        if self.jobs:
            env["CARGO_BUILD_JOBS"] = str(self.jobs)
            for name in JOB_SETTINGS:
                env.setdefault(name, str(self.jobs))
        if self.id:
            env[HELD] = self.id
        return env

    def follow(self, pid):
        """Keep the reservation while `pid` runs, even if this process dies."""
        found = processes().get(pid)
        if self._path and found:
            with self._ledger.gate(), contextlib.suppress(FileNotFoundError), self._path.open("r+") as file:
                entry = json.load(file)
                entry["children"].append([pid, found[1]])
                self._ledger.write(file, entry)

    @property
    def lock(self):
        """The file for a child to inherit, so that it holds the room if this process dies."""
        return (self._file.fileno(),) if self._file else ()

    def release(self):
        if self._file:
            with self._ledger.gate():
                self._path.unlink(missing_ok=True)
                self._file.close()
            self._file = None


def _say(text):
    print(f"capacity: {text}", file=sys.stderr, flush=True)


def _behind(kind, entry):
    return entry["blocks"] and (kind != "guest" or entry["kind"] == "guest")


def reserve(kind, *, jobs=None, memory=None, wait=None, place=ROOT, folder=None,
            limits=read_limits, clock=time.monotonic, sleep=time.sleep):
    """Wait for room for `kind` of work and return its `Reservation`.

    `jobs` and `memory` are used as given. `wait` is the longest wait in
    seconds, after which `GaveUp` is raised. Work inside a reservation shares
    it, and a guest inside one waits a minute at most for memory, since its
    parent cannot end first. Nothing is reserved on a hosted CI runner, which
    has one job, or with `CROWBAR_CAPACITY=off`."""
    off = os.environ.get("GITHUB_ACTIONS") == "true" or os.environ.get("CROWBAR_CAPACITY") == "off"
    if off and folder is None:
        return Reservation(jobs)
    try:
        ledger = Ledger(folder or state_folder())
        with ledger.gate():
            live = ledger.entries()
    except OSError as error:
        _say(f"not shared with other checkouts: {error.strerror or error}")
        return Reservation(jobs)
    held = next((entry for entry in live if entry["id"] == os.environ.get(HELD)), None)
    if held and kind != "guest":
        return Reservation(jobs or held["jobs"], ledger, ledger.folder / held["id"])

    place = str(Path(place).resolve())
    entry = {"kind": kind, "place": place, "name": Path(place).name, "owner": os.getpid(), "children": [],
             "active": False, "blocks": True, "jobs": 0, "memory": 0, "reason": "it has just asked"}
    path, file = ledger.add(entry)
    reservation = Reservation(None, ledger, path, file)
    began = clock()
    outside_since = told = None
    said = ""
    try:
        while True:
            with ledger.gate():
                live = ledger.entries()
                earlier = [other for other in live if not held and not other["active"] and other["id"] < path.name
                           and _behind(kind, other)]
                reading = limits()
                others = [other for other in live if other["active"] and not (held and other["id"] == held["id"])]
                answer = decide(kind, place, jobs, reading, others, memory)
                if held and answer.reason != SAME_CHECKOUT:
                    answer = replace(answer, outside=answer.jobs is None)
                now = clock()
                if earlier:
                    answer = Answer(None, answer.memory, f"{_holders(earlier)} asked first")
                if not answer.outside:
                    outside_since = None
                elif outside_since is None:
                    outside_since = now
                forced = answer.outside and now - outside_since >= OUTSIDE_GRACE
                if forced:
                    count = jobs or (0 if kind == "guest" else 1)
                    needs = NEEDS[kind].fixed + NEEDS[kind].each * count
                    answer = Answer(count, needs if memory is None else memory, answer.reason)
                entry.update(active=answer.jobs is not None, jobs=answer.jobs or 0, memory=answer.memory,
                             reason=answer.reason, blocks=answer.reason != SAME_CHECKOUT)
                ledger.write(file, entry)
            if answer.jobs is not None:
                if forced:
                    _say(f"starting anyway, with as little as possible: {answer.reason}")
                elif said:
                    _say(f"starting after {now - began:.0f} s")
                if reading.memory_free is None:
                    _say("free memory is unknown, so only processors are shared")
                reservation.jobs = answer.jobs or None
                return reservation
            if wait is not None and now - began >= wait:
                raise GaveUp(f"waited {wait:g} s: {answer.reason}")
            topic = answer.reason.split(" and ")[0]
            if topic != said or now - told >= REPEAT_NOTICE:
                _say(f"{kind} is waiting: {answer.reason}")
                said, told = topic, now
            sleep(POLL if wait is None else min(POLL, max(0, began + wait - now)))
    except BaseException:
        reservation.release()
        raise


def infer_kind(command):
    """The kind of work a command does, from its first words."""
    words = [Path(word).name for word in command[:4]]
    if "kani" in words or "verify.py" in words:
        return "proof"
    return "test" if {"test", "nextest", "unittest"} & set(words) else "build"


def explicit_jobs(command, environ):
    """The job count a Cargo or `verify.py` command or `CARGO_BUILD_JOBS` already states."""
    found = environ.get("CARGO_BUILD_JOBS", "")
    if {"cargo", "verify.py"} & {Path(word).name for word in command[:4]}:
        words = command[:command.index("--")] if "--" in command else command
        for word, following in zip(words, [*words[1:], ""]):
            if word in ("-j", "--jobs"):
                found = following
            elif word.startswith("--jobs="):
                found = word[7:]
            elif word.startswith("-j"):
                found = word[2:]
    return int(found) if found.isdigit() and int(found) else None


def _start(words, env, space, mask):
    """Start `words` once the reservation follows it, so it never runs unrecorded."""
    for number in signal.sigpending() - mask:
        if number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            raise SystemExit(128 + number)
    ready, go = os.pipe()
    pid = os.fork()
    if pid == 0:
        try:
            os.close(go)
            if os.read(ready, 1):
                signal.signal(signal.SIGPIPE, signal.SIG_DFL)
                signal.pthread_sigmask(signal.SIG_SETMASK, mask)
                os.execvpe(words[0], words, env)
        except OSError as error:
            _say(f"cannot run {words[0]}: {error.strerror}")
        finally:
            os._exit(127)
    os.close(ready)
    space.follow(pid)
    os.write(go, b"1")
    os.close(go)
    return pid


def _finish(pid, signals):
    """Pass signals on to `pid` until it ends. The terminal sends Ctrl+C to it directly."""
    while True:
        ended, status = os.waitpid(pid, os.WNOHANG)
        if ended:
            code = os.waitstatus_to_exitcode(status)
            return 128 - code if code < 0 else code
        sent = signal.sigwaitinfo(signals)
        if sent.si_signo != signal.SIGCHLD and (sent.si_signo != signal.SIGINT or sent.si_code != FROM_KERNEL):
            os.kill(pid, sent.si_signo)


def run(words, kind, jobs=None, memory=None, wait=None, scratch_bytes=0):
    """Run `words` in a reservation and return its exit code."""
    return run_all([words], kind, jobs=jobs, memory=memory, wait=wait, scratch_bytes=scratch_bytes)


def run_all(commands, kind, *, jobs=None, memory=None, wait=None, scratch_bytes=0):
    """Run commands in order in one reservation and stop at the first failure.

    Only the current command is signalled. Ignored signals stay ignored."""
    def stop(number, _):
        raise SystemExit(128 + number)

    signals = {number for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
               if signal.getsignal(number) != signal.SIG_IGN}
    for number in signals:
        signal.signal(number, stop)
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    with contextlib.ExitStack() as stack:
        extra = {}
        if scratch_bytes:
            folder = stack.enter_context(scratch.scratch(scratch_bytes))
            extra["TMPDIR"] = str(folder)
        space = stack.enter_context(reserve(kind, jobs=jobs, memory=memory, wait=wait))
        if scratch_bytes:
            scratch.check_space(folder, scratch_bytes, 1000)
        signals.add(signal.SIGCHLD)
        mask = signal.pthread_sigmask(signal.SIG_BLOCK, signals)
        try:
            env = {**space.environment(), **extra}
            for words in commands:
                status = _finish(_start(words, env, space, mask), signals)
                if status:
                    return status
            return 0
        finally:
            signal.pthread_sigmask(signal.SIG_SETMASK, mask)


def command(kind, *words):
    """`words` as a command that first reserves room for `kind` of work."""
    return [sys.executable, str(Path(__file__).resolve()), "run", "--kind", kind, "--", *map(str, words)]


def show_status():
    limits = read_limits()
    free = "unknown" if limits.memory_free is None else _gib(limits.memory_free)
    print(f"{limits.cpus} processors, {free} of memory free, {_gib(GUEST_MEMORY)} kept for a guest")
    ledger = Ledger(state_folder())
    with ledger.gate():
        live = ledger.entries()
    for entry in live:
        what = (f"{entry['jobs']} jobs, {_gib(entry['memory'])}" if entry["active"]
                else f"waiting: {entry['reason']}")
        print(f"{entry['kind']} in {entry['name']}: {what}")
    if not live:
        print("nothing is reserved")


def _positive(text):
    value = float(text)
    if not 0 < value < float("inf"):
        raise argparse.ArgumentTypeError("it must be more than 0")
    return value


def _count(text):
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError("it must be at least 1")
    return value


def main(argv=None):
    parser = argparse.ArgumentParser(description="Share processors and memory between checkouts.")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("status", help="show what is reserved and what is waiting")
    runner = actions.add_parser("run", help="wait for room, then run a command")
    runner.add_argument("--kind", choices=("build", "test", "proof"), help="default: taken from the command")
    runner.add_argument("--jobs", type=_count, help="use exactly this many jobs")
    runner.add_argument("--memory", type=_positive, metavar="GIB", help="reserve this much memory")
    runner.add_argument("--wait", type=_positive, metavar="SECONDS", help=f"give up after this long, with exit {GAVE_UP}")
    runner.add_argument("--scratch", type=_positive, metavar="GIB",
                        help="temporary space to check for and use (default: 2 for tests, none otherwise)")
    runner.add_argument("command", nargs=argparse.REMAINDER, help="-- and the command")
    args = parser.parse_args(argv)
    if args.action == "status":
        show_status()
        return 0
    words = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not words:
        parser.error("give the command to run after --")
    kind = args.kind or infer_kind(words)
    space = args.scratch or (2 if kind == "test" else 0)
    try:
        return run(words, kind, args.jobs or explicit_jobs(words, os.environ),
                   int(args.memory * GIB) if args.memory else None, args.wait, int(space * GIB))
    except (GaveUp, scratch.ScratchError) as error:
        _say(str(error))
        return GAVE_UP


if __name__ == "__main__":
    sys.exit(main())
