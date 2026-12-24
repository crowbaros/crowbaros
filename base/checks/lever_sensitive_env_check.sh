#!/bin/sh

PERSON_UID="${PERSON_UID:-1003}"
LAB_PASSWORD="${LAB_PASSWORD:-crowbar}"
LEVER_PERSON_SOCKET="/run/user/$PERSON_UID/crowbar-lever/person"
UNLOCK_LOG=/var/log/crowbar-unlock/current

u=$(getent passwd "$PERSON_UID" | cut -d: -f1)
h=$(getent passwd "$PERSON_UID" | cut -d: -f6)

app() { chpst -u "$u" /usr/local/bin/crowbar-launcher as-app "$@"; }

locked() {
    app dbus-send --session --print-reply --reply-timeout=5000 --dest=org.freedesktop.secrets \
        /org/freedesktop/secrets/collection/login org.freedesktop.DBus.Properties.Get \
        string:org.freedesktop.Secret.Collection string:Locked 2>/dev/null |
        awk '$1 == "variant" {print $3}'
}

daemon() {
    app dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
        org.freedesktop.DBus.GetConnectionUnixProcessID string:org.freedesktop.secrets 2>/dev/null |
        awk '$1 == "uint32" {print $2}'
}

kill_daemon() {
    d=$(daemon)
    [ -n "$d" ] && kill "$d"
    t=$(($(date +%s) + 10))
    while [ -n "$d" ] && [ -e "/proc/$d" ] && [ "$(date +%s)" -lt "$t" ]; do sleep 0.2; done
}

unlock_keyring() {
    n=$(grep -c ' KEYRING ' "$UNLOCK_LOG")
    printf '%s' "$LAB_PASSWORD" | chpst -u crowbar-shell python3 -c '
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(15)
s.connect("/run/crowbar-unlock/socket")
s.sendall(json.dumps({"password": sys.stdin.read()}).encode() + b"\n")
s.makefile().readline()
'
    t=$(($(date +%s) + 30))
    until [ "$(grep -c ' KEYRING ' "$UNLOCK_LOG")" -gt "$n" ]; do
        [ "$(date +%s)" -ge "$t" ] && break
        sleep 0.2
    done
}

lever_req() {
    chpst -u "$u" python3 -c '
import json, socket, struct, sys

def send_frame(sock, obj):
    raw = json.dumps(obj).encode("utf-8")
    sock.sendall(struct.pack(">I", len(raw)) + raw)

def recv_exact(sock, n):
    buf = b""
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise EOFError("short read")
        buf += chunk
    return buf

def recv_frame(sock):
    (length,) = struct.unpack(">I", recv_exact(sock, 4))
    return json.loads(recv_exact(sock, length).decode("utf-8"))

req = json.loads(sys.stdin.read())
s = socket.socket(socket.AF_UNIX)
s.settimeout(15)
s.connect(sys.argv[1])
send_frame(s, {"version": 1})
recv_frame(s)
send_frame(s, req)
while True:
    msg = recv_frame(s)
    if "reply" in msg:
        print(json.dumps(msg))
        break
' "$LEVER_PERSON_SOCKET"
}

wait_lever_person() {
    t=$(($(date +%s) + 30))
    until printf '{"op":"status"}' | lever_req >/dev/null 2>&1; do
        [ "$(date +%s)" -ge "$t" ] && break
        sleep 0.2
    done
}

tmp=$(mktemp -d /tmp/crowbar-secret-env.XXXXXX)
chmod 0755 "$tmp"

cleanup() {
    app secret-tool clear crowbaros lever-env instance boot-secret-acp variable CROWBAR_BOOT_SECRET >/dev/null 2>&1 || true
    sv stop /var/service/crowbar-lever >/dev/null 2>&1 || true
    rm -f "$h/.config/crowbaros/lever.json"
    rmdir "$h/.config/crowbaros" 2>/dev/null || true
    rm -rf "$h/.local/state/crowbaros/lever" "$tmp"
    sv start /var/service/crowbar-lever >/dev/null 2>&1 || true
    # Unlocking the keyring also unlocked the session; re-lock for downstream checks.
    /usr/local/bin/crowbar-unlock lock >/dev/null 2>&1 || true
}
trap cleanup EXIT

(umask 077; head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$tmp/secret")
expected_sha=$(sha256sum "$tmp/secret" | awk '{print $1}')

# Hash CROWBAR_BOOT_SECRET inside the mock ACP harness so the secret never enters logs or SQLite.
cat > "$tmp/acp-env-check.py" <<PY
#!/usr/bin/env python3
import hashlib, json, os, sys

OUT = "$tmp/seen.sha256"

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {},
                "agentInfo": {"name": "boot-env-acp", "version": "0.1.0"},
            },
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "boot-s-1"},
        })
    elif method == "session/prompt":
        val = os.environ.get("CROWBAR_BOOT_SECRET")
        digest = hashlib.sha256(val.encode("utf-8")).hexdigest() if val is not None else "MISSING"
        with open(OUT, "w", encoding="utf-8") as f:
            f.write(digest)
        sid = msg.get("params", {}).get("sessionId", "boot-s-1")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "env-checked"},
                },
            },
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"},
        })
PY
chmod 0755 "$tmp/acp-env-check.py"
chown "$u:$u" "$tmp" "$tmp/acp-env-check.py"

wait_lever_person

add_reply=$(printf '{"op":"add-instance","instance":{"id":"boot-secret-acp","kind":"acp","name":"Boot Secret ACP","accent":"#49D7E8","enabled":true,"program":"%s"}}' "$tmp/acp-env-check.py" | lever_req)
set_reply=$(python3 -c '
import json, sys
print(json.dumps({
    "op": "set-instance-secret",
    "instance": "boot-secret-acp",
    "name": "CROWBAR_BOOT_SECRET",
    "value": sys.stdin.read(),
}))
' < "$tmp/secret" | lever_req)

printf '%s' "$set_reply" | python3 -c '
import json, sys
secret = open(sys.argv[1], "r", encoding="utf-8").read()
raw = sys.stdin.read()
rep = json.loads(raw)
inst = rep.get("instance", {})
ok = (
    rep.get("reply") == "instance"
    and inst.get("sensitive_env") == ["CROWBAR_BOOT_SECRET"]
    and inst.get("sensitive_env_set") == ["CROWBAR_BOOT_SECRET"]
    and secret not in raw
)
print("set-reply", "ok" if ok else "bad")
' "$tmp/secret"

kill_daemon
echo "daemon-locked $(locked)"

t=$(($(date +%s) + 15))
locked_state=unknown
while [ "$(date +%s)" -lt "$t" ]; do
    insts=$(printf '{"op":"instances"}' | lever_req)
    locked_state=$(python3 -c '
import json, sys
data = json.loads(sys.argv[1])
for i in data.get("instances", []):
    if i.get("id") == "boot-secret-acp":
        print(i.get("state", ""))
        break
' "$insts")
    [ "$locked_state" = "locked" ] && break
    sleep 0.2
done
echo "locked-state $locked_state"

locked_send=$(printf '{"op":"send","thread":null,"instance":"boot-secret-acp","text":"should refuse"}' | lever_req)
locked_code=$(python3 -c 'import json, sys; print(json.loads(sys.argv[1]).get("code", ""))' "$locked_send")
echo "locked-send-code $locked_code"

unlock_keyring
t=$(($(date +%s) + 15))
recovered_state=unknown
recovered_set=no
while [ "$(date +%s)" -lt "$t" ]; do
    insts=$(printf '{"op":"instances"}' | lever_req)
    read -r recovered_state recovered_set <<EOF
$(python3 -c '
import json, sys
data = json.loads(sys.argv[1])
for i in data.get("instances", []):
    if i.get("id") == "boot-secret-acp":
        has_set = "yes" if i.get("sensitive_env_set") == ["CROWBAR_BOOT_SECRET"] else "no"
        print(i.get("state", "unknown"), has_set)
        break
' "$insts")
EOF
    [ "$recovered_state" = "ready" ] && [ "$recovered_set" = "yes" ] && break
    sleep 0.2
done
echo "recovered-state $recovered_state"
echo "recovered-set $recovered_set"

sv restart /var/service/crowbar-lever >/dev/null
wait_lever_person
t=$(($(date +%s) + 15))
ready_after_restart=no
while [ "$(date +%s)" -lt "$t" ]; do
    insts=$(printf '{"op":"instances"}' | lever_req)
    ready_after_restart=$(printf '%s' "$insts" | python3 -c '
import json, sys
data = json.loads(sys.stdin.read())
for i in data.get("instances", []):
    if i.get("id") == "boot-secret-acp":
        ok = i.get("state") == "ready" and i.get("sensitive_env_set") == ["CROWBAR_BOOT_SECRET"]
        print("yes" if ok else "no")
        break
')
    [ "$ready_after_restart" = "yes" ] && break
    sleep 0.2
done

send_reply=$(printf '{"op":"send","thread":null,"instance":"boot-secret-acp","text":"check env"}' | lever_req)
echo "send-reply $(python3 -c 'import json, sys; print(json.loads(sys.argv[1]).get("reply", ""))' "$send_reply")"

t=$(($(date +%s) + 20))
until [ -s "$tmp/seen.sha256" ]; do
    [ "$(date +%s)" -ge "$t" ] && break
    sleep 0.2
done
seen_sha=$(cat "$tmp/seen.sha256" 2>/dev/null || true)
if [ "$seen_sha" = "$expected_sha" ]; then
    echo "env-match yes"
else
    echo "env-match no"
fi

python3 -c '
import glob, os, re, sys
secret = open(sys.argv[1], "rb").read()
home = sys.argv[2]
settings = os.path.join(home, ".config/crowbaros/lever.json")
settings_bytes = open(settings, "rb").read()
file_has_name = b"CROWBAR_BOOT_SECRET" in settings_bytes
state = os.path.join(home, ".local/state/crowbaros/lever")
stores = [path for path in glob.glob(os.path.join(state, "lever*.sqlite*")) if os.path.isfile(path)]
read = any(re.search(r"/lever-v\d+-[0-9a-f]{8}\.sqlite$", path) for path in stores)
leaked = 0
for path in [
    settings,
    os.path.join(state, "lever.log"),
    "/var/log/crowbar-lever/current",
    *stores,
]:
    if os.path.isfile(path):
        if secret in open(path, "rb").read():
            leaked += 1
print("file-has-name", int(file_has_name))
print("leaked", leaked if read else "unknown")
' "$tmp/secret" "$h"

rm_reply=$(printf '{"op":"remove-instance","id":"boot-secret-acp"}' | lever_req)
echo "remove-reply $(python3 -c 'import json, sys; print(json.loads(sys.argv[1]).get("reply", ""))' "$rm_reply")"

if [ "$(locked)" != "false" ]; then
    echo "keyring-after-remove locked-or-unreachable"
else
    after_val=$(app timeout 10 secret-tool lookup crowbaros lever-env instance boot-secret-acp variable CROWBAR_BOOT_SECRET 2>/dev/null)
    after_rc=$?
    if [ "$after_rc" -ne 0 ] && [ -z "$after_val" ]; then
        echo "keyring-after-remove gone"
    else
        echo "keyring-after-remove still-present"
    fi
fi

echo "prompts $(grep -c 'Prompter' /var/log/crowbar-launcher/current)"

trap - EXIT
cleanup
wait_lever_person
