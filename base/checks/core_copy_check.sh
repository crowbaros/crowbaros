#!/bin/sh
# Over SSH the person's password stands in for Fulcrum's ask (ADR 0054), so a terminal answers it here.

CORE=$(ls -t /var/log/crowbar-cores | grep '^core\.sleep\.' | head -n 1)
echo "core $CORE"
COPY="$HOME/.cache/crowbaros/cores/$CORE"
crowbar diagnostics core "$CORE" </dev/null >/dev/null 2>&1
echo "no-terminal-rc $?"
python3 - "$PASSWORD" "$CORE" <<'PY'
import os
import pty
import select
import sys
import time

password = sys.argv[1].encode()
pid, fd = pty.fork()
if pid == 0:
    os.execvp("crowbar", ["crowbar", "diagnostics", "core", sys.argv[2]])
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
os.write(fd, password + b"\r")
until(None, 120)
_, status = os.waitpid(pid, 0)
print("rc", os.waitstatus_to_exitcode(status))
for line in seen.decode(errors="replace").splitlines():
    print("said", line.strip())
PY
stat -c 'copy %U %a' "$COPY"
stat -c 'bytes %s' "$COPY"
echo "parts $(ls -A "$(dirname "$COPY")" | grep -c '\.part$')"
stat -c 'folder %U %a' "$(dirname "$COPY")"
echo "is $(head -c 4 "$COPY" | tail -c 3)"
