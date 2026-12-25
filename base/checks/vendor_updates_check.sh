#!/bin/sh

PROGRAM=/usr/local/bin/crowbar
NAME=crowbar-check-tool
SERVICE=crowbar-vendor-updates
SHELL_LOG=/var/log/crowbar-shell/current
u=$(getent passwd 1003 | cut -d: -f1)
h=$(getent passwd 1003 | cut -d: -f6)
READY="$h/.local/state/crowbaros/software/ready.json"
RECIPES="$h/.config/crowbaros/recipes"
w=$(mktemp -d)
chmod 755 "$w"
person() { chpst -u "$u" env HOME="$h" "$@" </dev/null; }

python3 - "$w" <<'PY'
import hashlib, io, os, sys, tarfile
w = sys.argv[1]
for version in ("1.0.0", "2.0.0"):
    script = f"#!/bin/sh\necho 'crowbar-check-tool {version}'\n".encode()
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as tarball:
        info = tarfile.TarInfo("tool")
        info.size, info.mode = len(script), 0o755
        tarball.addfile(info, io.BytesIO(script))
    os.makedirs(f"{w}/www/download/v{version}")
    with open(f"{w}/www/download/v{version}/tool.tar.gz", "wb") as f:
        f.write(buffer.getvalue())
    with open(f"{w}/sha256-{version}", "w") as f:
        f.write(hashlib.sha256(buffer.getvalue()).hexdigest())
os.makedirs(f"{w}/www/repos/stand-in/tool/releases")
PY

python3 -c '
import functools, http.server, sys
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
with open(sys.argv[2] + ".part", "w") as f:
    f.write(str(server.server_address[1]))
__import__("os").rename(sys.argv[2] + ".part", sys.argv[2])
server.serve_forever()
' "$w/www" "$w/port" >/dev/null 2>"$w/requests" &
server=$!
t=$(($(date +%s) + 10))
until [ -s "$w/port" ]; do [ "$(date +%s)" -ge "$t" ] && break; sleep 0.1; done
port=$(cat "$w/port" 2>/dev/null)
publish() {
  printf '{"tag_name":"v%s","assets":[{"name":"tool.tar.gz","browser_download_url":"http://127.0.0.1:%s/download/v%s/tool.tar.gz","digest":"sha256:%s"}]}\n' \
    "$1" "$port" "$1" "$(cat "$w/sha256-$1")" > "$w/www/repos/stand-in/tool/releases/latest"
}

person mkdir -p "$RECIPES"
cat > "$RECIPES/$NAME.toml" <<RECIPE
description = "A stand-in tool for Base's boot check"
format = "tarball"
updates_itself = false
version = ["$NAME", "--version"]

[origin]
github = "stand-in/tool"
api = "http://127.0.0.1:$port"

[assets]
x86_64 = "tool.tar.gz"

[checksum]
source = "github-digest"

[links]
$NAME = "tool"
RECIPE
chown "$u:" "$RECIPES/$NAME.toml"

publish 1.0.0
person "$PROGRAM" vendor-apps install "$NAME" >/dev/null 2>&1
echo "install-rc $?"
publish 2.0.0
: > "$w/requests"
echo "check $(person "$PROGRAM" vendor-apps check "$NAME" 2>&1)"

sv stop "$SERVICE" >/dev/null
rm -f "$READY"
cards() { n=$(grep -c "SHELL notification " "$SHELL_LOG" 2>/dev/null); echo "${n:-0}"; }
ready() {
  python3 -c 'import json, sys; print(*(a["release"] for a in json.load(open(sys.argv[1]))["apps"] if a["name"] == sys.argv[2]))' \
    "$READY" "$NAME" 2>/dev/null || echo unreadable
}
waits() {
  t=$(($(date +%s) + $2))
  until [ "$(ready)" = "$1" ]; do [ "$(date +%s)" -ge "$t" ] && break; sleep 0.2; done
  echo "$(ready)"
}
before=$(cards)
sv start "$SERVICE" >/dev/null
echo "ready $(waits v2.0.0 120)"
echo "owner $(stat -c '%u %a' "$READY" 2>/dev/null)"
sleep 2
echo "cards $(($(cards) - before))"
echo "fetched $(grep -a -c 'v2.0.0/tool.tar.gz' "$w/requests")"
echo "run $(person "$h/.local/bin/$NAME" --version 2>&1)"
echo "process $(pgrep -u "$u" -x -f /usr/local/bin/$SERVICE | wc -l)"

person "$PROGRAM" vendor-apps update "$NAME" >/dev/null 2>&1
echo "updated $(person "$h/.local/bin/$NAME" --version 2>&1)"
echo "left [$(waits "" 20)]"

person "$PROGRAM" vendor-apps remove "$NAME" >/dev/null 2>&1
sv stop "$SERVICE" >/dev/null
rm -f "$READY" "$RECIPES/$NAME.toml"
sv start "$SERVICE" >/dev/null
kill "$server" 2>/dev/null
rm -rf "$w"
echo done
