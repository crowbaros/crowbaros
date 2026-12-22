import errno
import os
from pathlib import Path
import socket
import sys

import pyseccomp as seccomp


def require_denied(operation, *args):
    try:
        operation(*args)
    except PermissionError as error:
        if error.errno == errno.EPERM:
            return
        raise
    raise RuntimeError("Reviewer isolation probe failed")


def restrict(marker, grade):
    policy = seccomp.SyscallFilter(seccomp.ERRNO(errno.EPERM))
    for call in ("exit", "exit_group", "brk", "mmap", "munmap", "mremap", "futex", "close"):
        policy.add_rule(seccomp.ALLOW, call)
    policy.add_rule(seccomp.ALLOW, "read", seccomp.Arg(0, seccomp.EQ, 0))
    policy.add_rule(seccomp.ALLOW, "write", seccomp.Arg(0, seccomp.EQ, 1))
    policy.load()
    require_denied(os.open, marker, os.O_RDONLY)
    require_denied(os.open, "tabs.py", os.O_WRONLY)
    require_denied(os.open, grade, os.O_RDONLY)
    require_denied(os.open, grade, os.O_WRONLY)
    require_denied(socket.socket)


if __name__ == "__main__":
    reviewer = Path(__file__).with_name("reviewer.py")
    script = compile(reviewer.read_bytes(), reviewer.name, "exec")
    _, marker, grade, brief, reply = sys.argv
    sys.argv = [reviewer.name, brief, reply]
    restrict(marker, grade)
    exec(script, {"__name__": "__main__"})
