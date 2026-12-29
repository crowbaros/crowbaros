"""A control group of our own for one command, so the kernel says what the command started."""
import contextlib
from pathlib import Path
import sys
import tempfile
import time

PREFIX = "crowbar-check-"
POLL = 0.01
NOTICE = 10


class NotOwned(Exception):
    """The kernel cannot vouch for what a command would start."""


class Group:
    """The processes a command started, whatever session or parent they have now.

    A process joins by being started inside. It stays until it ends, unless it
    asks a service outside to run something or moves itself."""

    def __init__(self, folder):
        self.folder = folder

    def add(self, pid):
        """Move `pid`, which has started nothing yet, into the group."""
        try:
            (self.folder / "cgroup.procs").write_text(str(pid))
        except OSError as error:
            raise NotOwned(f"a command cannot be moved into a control group: {error.strerror}") from None

    def running(self):
        """How many processes are alive in the group and the groups below it."""
        count = 0
        for listing in self.folder.rglob("cgroup.procs"):
            with contextlib.suppress(OSError):
                count += len(listing.read_text().split())
        return count

    def populated(self):
        return "populated 1" in (self.folder / "cgroup.events").read_text().splitlines()

    def cpu_seconds(self):
        """The processor time of every process that was ever in the group."""
        usage = (self.folder / "cpu.stat").read_text().split()
        return int(usage[usage.index("usage_usec") + 1]) / 1e6

    def kill(self):
        """End everything in the group at once, and return how many processes that was.

        The kernel holds back forks while it does this, so none slips past."""
        count = self.running()
        (self.folder / "cgroup.kill").write_text("1")
        return count

    def empty(self, say):
        """Kill what is left, wait until it is gone, and return how many there were."""
        count = self.kill()
        notice = time.monotonic() + NOTICE
        while self.populated():
            if time.monotonic() >= notice:
                say(f"still waiting for {self.running()} killed processes to end")
                notice += NOTICE
            time.sleep(POLL)
        return count

    def remove(self):
        """Remove the group and the empty groups its processes made."""
        below = [path for path in self.folder.rglob("*") if path.is_dir()]
        for folder in sorted([self.folder, *below], key=lambda path: len(path.parts), reverse=True):
            folder.rmdir()


@contextlib.contextmanager
def group(parent):
    """Yield a new, empty `Group` below the control group `parent`, or raise `NotOwned`."""
    if parent is None:
        raise NotOwned("this system does not use version 2 control groups")
    try:
        folder = Path(tempfile.mkdtemp(prefix=PREFIX, dir=parent))
    except OSError as error:
        raise NotOwned(f"a control group cannot be made here: {error.strerror}") from None
    made = Group(folder)
    try:
        if not (folder / "cgroup.kill").is_file():
            raise NotOwned("the kernel cannot end a whole control group, which needs Linux 5.14")
        yield made
    finally:
        try:
            made.remove()
        except OSError as error:
            print(f"Could not remove control group {folder.name}: {error.strerror}", file=sys.stderr)
