#!/bin/sh
# Guest script for the crowbar-install boot check, run as the person over
# SSH. It serves a stand-in for a tool's release on GitHub on the guest's
# loopback address, installs the tool from a recipe of the person's own,
# runs it, lists it, and removes it, and asks whether Void carries a name
# with no recipe. Nothing comes from a vendor. It leaves the home as it found
# it, but for the folders the command makes and its lock.

PROGRAM=${CROWBAR_INSTALL:-/usr/local/bin/crowbar-install}
NAME=crowbar-check-tool
RECIPES="$HOME/.config/crowbaros/recipes"
w=$(mktemp -d)

# The tool: a tarball holding one program that says its version.
python3 - "$w" <<'PY'
import hashlib, io, os, sys, tarfile
w = sys.argv[1]
script = b"#!/bin/sh\necho 'crowbar-check-tool 1.0.0'\n"
buffer = io.BytesIO()
with tarfile.open(fileobj=buffer, mode="w:gz") as tarball:
    info = tarfile.TarInfo("tool")
    info.size, info.mode = len(script), 0o755
    tarball.addfile(info, io.BytesIO(script))
os.makedirs(f"{w}/www/download")
os.makedirs(f"{w}/www/repos/stand-in/tool/releases")
with open(f"{w}/www/download/tool.tar.gz", "wb") as f:
    f.write(buffer.getvalue())
with open(f"{w}/sha256", "w") as f:
    f.write(hashlib.sha256(buffer.getvalue()).hexdigest())
PY

# The stand-in serves the folder on a port of its own on 127.0.0.1.
python3 -c '
import functools, http.server, sys
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
with open(sys.argv[2] + ".part", "w") as f:
    f.write(str(server.server_address[1]))
__import__("os").rename(sys.argv[2] + ".part", sys.argv[2])
server.serve_forever()
' "$w/www" "$w/port" >/dev/null 2>&1 &
server=$!
t=$(($(date +%s) + 10))
until [ -s "$w/port" ]; do [ "$(date +%s)" -ge "$t" ] && break; sleep 0.1; done
port=$(cat "$w/port" 2>/dev/null)
sha=$(cat "$w/sha256")
printf '{"tag_name":"v1.0.0","assets":[{"name":"tool.tar.gz","browser_download_url":"http://127.0.0.1:%s/download/tool.tar.gz","digest":"sha256:%s"}]}\n' \
  "$port" "$sha" > "$w/www/repos/stand-in/tool/releases/latest"

mkdir -p "$RECIPES"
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

echo "uid $(id -u)"
echo "found $(command -v crowbar-install)"
echo "shipped $(stat -c '%U %a' /usr/share/crowbaros/recipes/codex.toml)"
out=$("$PROGRAM" "$NAME" </dev/null 2>&1)
echo "install-rc $?"
printf '%s\n' "$out" | sed 's/^/install-out /'
echo "run $("$HOME/.local/bin/$NAME" --version 2>&1)"
echo "link $(readlink "$HOME/.local/bin/$NAME")"
echo "home $HOME"
echo "list $("$PROGRAM" --list </dev/null 2>&1 | grep "^$NAME ")"
mkdir -p "$HOME/.$NAME" && echo kept > "$HOME/.$NAME/data"
out=$("$PROGRAM" --remove "$NAME" </dev/null 2>&1)
echo "remove-rc $?"
[ -e "$HOME/.local/bin/$NAME" ] || [ -L "$HOME/.local/bin/$NAME" ] && echo "left link"
[ -e "$HOME/.local/share/crowbaros/apps/$NAME" ] && echo "left folder"
echo "data $(cat "$HOME/.$NAME/data" 2>/dev/null)"
echo "void $("$PROGRAM" ripgrep </dev/null 2>&1 | grep "Void's repositories")"

kill "$server" 2>/dev/null
rm -rf "$w" "$HOME/.$NAME" "$RECIPES/$NAME.toml"
echo done
