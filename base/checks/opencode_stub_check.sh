#!/bin/sh
# Guest script for the OpenCode + stub Model boot check. Runs in the lab guest
# against `/usr/local/lib/crowbar-lab/stub-model.py`, with OpenCode's other
# Models and catalogue fetch switched off, and cleans up back to a pristine
# idle Lever afterwards.

PERSON_UID="${PERSON_UID:-1003}"
LEVER_PERSON_SOCKET="/run/user/$PERSON_UID/crowbar-lever/person"
VERSION_FRAME="${VERSION_FRAME:-0000000d7b2276657273696f6e223a317d}"
STATUS_FRAME="${STATUS_FRAME:-0000000f7b226f70223a22737461747573227d}"
PROBE_TIMEOUT="${PROBE_TIMEOUT:-3}"

u=$(getent passwd "$PERSON_UID" | cut -d: -f1)
h=$(getent passwd "$PERSON_UID" | cut -d: -f6)

probe() {
    chpst -u "$2" python3 -c '
import socket, struct, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(float(sys.argv[4]))
def recv_exact(n):
    buf = b""
    while len(buf) < n and (more := s.recv(n - len(buf))):
        buf += more
    return buf
try:
    s.connect(sys.argv[1])
    vframe = bytes.fromhex(sys.argv[2])
    s.sendall(vframe)
    vreply = recv_exact(len(vframe))
    if not vreply:
        print("refused")
        sys.exit(0)
    s.sendall(bytes.fromhex(sys.argv[3]))
    hdr = recv_exact(4)
    if len(hdr) < 4:
        print("short")
        sys.exit(0)
    (length,) = struct.unpack(">I", hdr)
    body = recv_exact(length)
    print("ok", vreply.hex(), body.decode())
except (ConnectionResetError, BrokenPipeError):
    print("refused")
except OSError as error:
    print("error:", error.strerror or error)
' "$1" "$VERSION_FRAME" "$STATUS_FRAME" "$PROBE_TIMEOUT" 2>&1
}

wait_lever_person() {
    t=$(($(date +%s) + 30))
    until s=$(probe "$LEVER_PERSON_SOCKET" "$u") && case "$s" in "ok $VERSION_FRAME "*) true ;; *) false ;; esac; do
        [ "$(date +%s)" -ge "$t" ] && break
        sleep 0.2
    done
}

echo "person $u"
cd "$h" || exit 1
if pgrep -x opencode >/dev/null 2>&1; then
    echo "idle-before running"
else
    echo "idle-before none"
fi

tmp=$(mktemp -d /tmp/crowbar-stub-check.XXXXXX)
stub_pid=""

cleanup() {
    [ -n "$stub_pid" ] && kill "$stub_pid" 2>/dev/null || true
    sv stop /var/service/crowbar-lever >/dev/null 2>&1 || true
    pkill -x opencode 2>/dev/null || true
    rm -f "$h/.config/crowbaros/lever.json"
    rmdir "$h/.config/crowbaros" 2>/dev/null || true
    rm -rf "$h/.config/opencode" "$h/.local/share/opencode" "$h/.local/state/crowbaros/lever" "$tmp"
    sv start /var/service/crowbar-lever >/dev/null 2>&1 || true
}
trap cleanup EXIT

install -d -o "$u" -g "$u" -m 700 "$h/.config/crowbaros"
cat > "$h/.config/crowbaros/lever.json" <<'LEVERCFG'
{
  "version": 1,
  "instances": [
    {
      "id": "opencode",
      "kind": "opencode",
      "name": "OpenCode",
      "accent": "#8a7a6a",
      "enabled": true,
      "program": "/usr/local/bin/opencode",
      "args": ["acp"],
      "env": {
        "OPENCODE_DISABLE_MODELS_FETCH": "1"
      }
    }
  ]
}
LEVERCFG
chown "$u:$u" "$h/.config/crowbaros/lever.json"
chmod 0600 "$h/.config/crowbaros/lever.json"
sv restart /var/service/crowbar-lever >/dev/null
wait_lever_person

refused_err=$(su -s /bin/sh "$u" -c '/usr/local/bin/crowbar-agent "hello" >/dev/null' 2>&1)
rc=$?
echo "refused-rc $rc"
echo "refused-err $(printf '%s' "$refused_err" | tr '\n' ' ')"

cat > "$tmp/script.json" <<'SCRIPT'
{
  "models": ["stub-1", "stub-2"],
  "rules": [
    {
      "match": "run-whoami",
      "reasoning": "Checking whoami.",
      "tool_call": {
        "name": "shell",
        "arguments": {"command": "id -un && id -u", "description": "Check current user"}
      },
      "after_tool": "Command ran on {model} as: {tool_output}"
    },
    {
      "match": "hello",
      "reply": "Hello from {model}!"
    }
  ],
  "default_reply": "Stub ({model}): {prompt}"
}
SCRIPT

python3 /usr/local/lib/crowbar-lab/stub-model.py --script "$tmp/script.json" --port-file "$tmp/port" --log "$tmp/stub.jsonl" >/dev/null 2>&1 &
stub_pid=$!

t=$(($(date +%s) + 15))
until [ -s "$tmp/port" ]; do
    [ "$(date +%s)" -ge "$t" ] && break
    sleep 0.2
done

port=$(cat "$tmp/port")
install -d -o "$u" -g "$u" -m 700 "$h/.config/opencode"
cat > "$h/.config/opencode/opencode.json" <<CFG
{
  "provider": {
    "stub": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Stub",
      "options": {
        "baseURL": "http://127.0.0.1:$port/v1",
        "apiKey": "stub-key"
      },
      "models": {
        "stub-1": {"name": "Stub One"},
        "stub-2": {"name": "Stub Two"}
      }
    }
  },
  "model": "stub/stub-1",
  "enabled_providers": ["stub"]
}
CFG
chown "$u:$u" "$h/.config/opencode/opencode.json"
cfg_before=$(sha256sum "$h/.config/opencode/opencode.json" | awk '{print $1}')

sv restart /var/service/crowbar-lever >/dev/null
wait_lever_person

models_out=$(su -s /bin/sh "$u" -c '/usr/local/bin/crowbar-agent models' 2>&1)
rc=$?
echo "models-rc $rc"
printf '%s\n' "$models_out" | sed 's/^/models-out /'

hello_out=$(su -s /bin/sh "$u" -c '/usr/local/bin/crowbar-agent "hello"' 2>"$tmp/hello.err")
rc=$?
echo "hello-rc $rc"
printf '%s\n' "$hello_out" | sed 's/^/hello-out /'
[ "$rc" -ne 0 ] && printf '%s\n' "$(cat "$tmp/hello.err")" | sed 's/^/hello-err /'

tid=$(su -s /bin/sh "$u" -c '/usr/local/bin/crowbar-agent --list' | awk 'NR==1{print $1}')
su -s /bin/sh "$u" -c "/usr/local/bin/crowbar-agent --resume '$tid' --model stub/stub-2" >/dev/null 2>&1
echo "set-model-rc $?"

: >"$tmp/cmd.err"
timeout 90 su -s /bin/sh "$u" -c "/usr/local/bin/crowbar-agent --resume '$tid' 'please run-whoami'" >"$tmp/cmd.out" 2>"$tmp/cmd.err" &
cmd_pid=$!

t=$(($(date +%s) + 45))
until grep -q 'Answer with:' "$tmp/cmd.err"; do
    [ "$(date +%s)" -ge "$t" ] && break
    sleep 0.2
done
echo "request-asked $(grep '^\[request\] Run:' "$tmp/cmd.err" | head -1)"
rid=$(grep 'Answer with:' "$tmp/cmd.err" | head -1 | awk '{for (i = 1; i < NF; i++) if ($i == "--answer") print $(i + 1)}')
su -s /bin/sh "$u" -c "/usr/local/bin/crowbar-agent --resume '$tid' --answer '$rid' once" >/dev/null 2>&1
echo "answer-rc $?"

wait "$cmd_pid"
rc=$?
cmd_out=$(cat "$tmp/cmd.out")
echo "cmd-rc $rc"
printf '%s\n' "$cmd_out" | sed 's/^/cmd-out /'
[ "$rc" -ne 0 ] && printf '%s\n' "$(cat "$tmp/cmd.err")" | sed 's/^/cmd-err /'

oc_rss=$(ps -C opencode -o rss= 2>/dev/null | awk '{s+=$1; n+=1} END{printf "%d %d", n+0, s+0}')
echo "opencode-working $oc_rss"
thread_cg=no
if [ -n "$tid" ] && [ -r "/sys/fs/cgroup/crowbar-lever/threads/$tid/cgroup.procs" ]; then
    for p in $(cat "/sys/fs/cgroup/crowbar-lever/threads/$tid/cgroup.procs" 2>/dev/null); do
        if [ "$(cat "/proc/$p/comm" 2>/dev/null)" = "opencode" ] \
            && [ "$(cat "/proc/$p/cgroup" 2>/dev/null)" = "0::/crowbar-lever/threads/$tid" ]; then
            thread_cg=yes
            break
        fi
    done
fi
echo "thread-cgroup $thread_cg"

cfg_after=$(sha256sum "$h/.config/opencode/opencode.json" | awk '{print $1}')
if [ "$cfg_before" = "$cfg_after" ]; then
    echo "config-unchanged yes"
else
    echo "config-unchanged no"
fi

trap - EXIT
cleanup
wait_lever_person

if pgrep -x opencode >/dev/null 2>&1; then
    echo "idle-after running"
else
    echo "idle-after none"
fi
