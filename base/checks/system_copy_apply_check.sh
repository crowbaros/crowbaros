#!/bin/sh

ONE=/etc/apply-check-one
TWO=/etc/apply-check-two
THREE=/etc/apply-check-three
OUT=$(mktemp -d)

as_root() {
    printf '%s\n' "$PASSWORD" | sudo -S -p '' "$@" 2>/dev/null
}

held() {
    for file in "$ONE" "$TWO" "$THREE"; do
        stat -c %a "$file"
        cat "$file"
    done 2>&1 | xargs
}

others() {
    find /etc -xdev ! -path '/etc/resolv.conf*' ! -path '/etc/sv/*/supervise*' ! -path /etc ! -path "$ONE" ! -path "$TWO" ! -path "$THREE" \
        -printf '%p %m %u %g %s %C@ %l\n' 2>/dev/null | sort | sha256sum | cut -d ' ' -f 1
}

field() {
    python3 -c 'import json, sys
value = json.load(open(sys.argv[1]))
for key in sys.argv[2].split("."):
    value = value[int(key)] if key.isdigit() else value[key]
print(value)' "$OUT/$1" "$2" 2>/dev/null
}

apply() {
    asked "$1" "$2" "$3" system-copy apply "$id" --digest "$digest" --json -- "$ONE" "$TWO"
}

asked() {
    label=$1 answer=$2 meanwhile=$3
    shift 3
    python3 - "$label" "$answer" "$meanwhile" "$PASSWORD" "$OUT/$label" "$@" <<'PY'
import os
import pty
import re
import select
import subprocess
import sys
import time

label, answer, meanwhile, password, answered = sys.argv[1:6]
pid, fd = pty.fork()
if pid == 0:
    os.execvp("crowbar", ["crowbar", *sys.argv[6:]])
seen = b""


def until(marker, seconds):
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
            return False
        if not chunk:
            return False
        seen += chunk
    return True


if until(b"Password for ", 60):
    print(f"{label}-asked 1")
    if meanwhile:
        subprocess.run(["sh", "-c", meanwhile], check=True, stdin=subprocess.DEVNULL)
    shown = seen
    os.write(fd, password.encode() + b"\r" if answer == "yes" else b"\x03")
    seen = b""
    until(None, 60)
else:
    print(f"{label}-asked 0")
    shown, seen = b"", seen
_, status = os.waitpid(pid, 0)
print(f"{label}-rc", os.waitstatus_to_exitcode(status))
if label == "yes":
    for line in shown.decode(errors="replace").splitlines():
        print("shown", line.strip())
said = seen.decode(errors="replace")
found = re.search(r"\{.*\}", said, re.S)
with open(answered, "w") as out:
    out.write(found.group() if found else said)
PY
}

applied() {
    crowbar system-copy applied --json > "$OUT/applied"
}

recorded() {
    python3 -c 'import json, sys
print(len(json.load(open(sys.argv[1]))["records"]))' "$OUT/applied"
}

helper() {
    pgrep -o -f '^(/usr/local/bin/)?crowbar-root-helper( |$)'
}

echo "uid $(id -u)"
as_root sh -c "umask 022; for file in $ONE $TWO $THREE; do echo before > \$file; done"
echo "first $(held)"
others > "$OUT/before"
applied
earlier=$(recorded)

crowbar system-copy create --json > "$OUT/made"
id=$(field made id)
crowbar system-copy run "$id" --json -- sh -c "for file in $ONE $TWO $THREE; do echo after >> \$file; done; chmod 755 $TWO" > /dev/null
echo "run-rc $?"
crowbar system-copy changes "$id" --json > "$OUT/changes"
digest=$(field changes digest)

apply refused no ''
echo "refused-held $(held)"
apply meanwhile yes "printf '%s\n' '$PASSWORD' | sudo -S -p '' sh -c 'echo other > $TWO' 2>/dev/null"
echo "meanwhile-held $(held)"
apply stale yes ''
echo "stale-held $(held)"
as_root sh -c "echo before > $TWO"
applied
echo "records $(($(recorded) - earlier))"

apply yes yes ''
echo "yes-held $(held)"
apply again yes ''
asked undone yes '' system-copy undo "$(field yes record)" --json
echo "undone-held $(held)"

before=$(helper)
(as_root strace -f -p "$before" -o /dev/null -e trace=rename,renameat,renameat2 \
    -e inject=rename,renameat,renameat2:signal=KILL:when=3) &
tracer=$!
waited=0
while [ "$(awk '/^TracerPid:/ {print $2}' "/proc/$before/status")" = 0 ] && [ "$waited" -lt 100 ]; do
    sleep 0.1
    waited=$((waited + 1))
done
apply killed yes ''
wait "$tracer"
echo "killed-held $(held)"
waited=0
until applied 2>/dev/null && [ "$(helper)" != "$before" ]; do
    [ "$waited" -ge 100 ] && break
    sleep 0.3
    waited=$((waited + 1))
done
echo "killed-state $(field applied records.0.state) $(field applied records.0.files.0.state) $(field applied records.0.files.1.state)"
echo "temporary $(find /etc -name '.crowbar-*' 2>/dev/null | wc -l)"
asked recovered yes '' system-copy undo "$(field applied records.0.record)" --json
echo "recovered-held $(held)"
applied
echo "states $(field applied records.0.state) $(field applied records.1.state) $(field applied records.2.state) $(field applied records.3.state)"

others > "$OUT/after"
echo "others $(cmp -s "$OUT/before" "$OUT/after" && echo same || echo changed)"
crowbar system-copy discard "$id" --json > /dev/null
echo "discard-rc $?"
as_root rm -f "$ONE" "$TWO" "$THREE"
rm -rf "$OUT"
