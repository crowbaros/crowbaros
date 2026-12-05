#!/bin/sh
# Guest script for the root helper's SSH check, run as the person over SSH
# (ADR 0054). Over SSH the person's own act as root takes their password at
# the terminal, and raises no ask on the local display. With no terminal it
# asks nothing and runs nothing. A wrong password is refused,
# with nothing echoed, and asked again; the right one runs the act. The act
# makes a system snapshot with a label of its own: it needs no network, and
# changes no system file.
#
# Set before it: PASSWORD, the lab account's password, and WRONG, a password
# that is not it.

echo "loginuid $(cat /proc/self/loginuid)"
echo "uid $(id -u)"
LABEL=ssh-check-$(date +%s)
echo "label $LABEL"
crowbar snapshots create "$LABEL" </dev/null >/dev/null 2>&1
echo "no-terminal-rc $?"
python3 - "$PASSWORD" "$WRONG" "$LABEL" <<'PY'
import os
import pty
import select
import sys
import time

password, wrong = (arg.encode() for arg in sys.argv[1:3])
pid, fd = pty.fork()
if pid == 0:
    os.execvp("crowbar", ["crowbar", "snapshots", "create", sys.argv[3]])
seen = b""


def until(marker, seconds=60):
    """Reads the terminal until `marker` shows, it closes, or time is up."""
    global seen
    end = time.monotonic() + seconds
    while marker is None or marker not in seen:
        left = end - time.monotonic()
        if left <= 0 or not select.select([fd], [], [], left)[0]:
            return False
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            return marker is None
        if not chunk:
            return marker is None
        seen += chunk
    return True


print("asked", int(until(b"Password for ")))
for line in seen.decode(errors="replace").splitlines():
    print("prompt", line.strip())
os.write(fd, wrong + b"\r")
print("wrong-told", int(until(b"Wrong password.")))
os.write(fd, password + b"\r")
until(None, 300)
_, status = os.waitpid(pid, 0)
print("rc", os.waitstatus_to_exitcode(status))
print("echoed", int(wrong in seen))
PY
crowbar snapshots list --json | grep -q "\"$LABEL\""
echo "listed $?"
