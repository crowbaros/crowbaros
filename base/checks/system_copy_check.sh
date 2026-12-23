#!/bin/sh

STORE="${XDG_STATE_HOME:-$HOME/.local/state}/crowbaros/system-copies"
OUT=$(mktemp -d)
exec </dev/null

real() {
    find /etc /usr /opt -xdev ! -type d ! -path '/etc/resolv.conf*' -printf '%p %m %u %g %s %C@ %l\n' 2>/dev/null \
        | sort | sha256sum | cut -d ' ' -f 1
    find /etc -xdev -type f ! -path '/etc/resolv.conf*' -readable -exec sha256sum {} + | sort | sha256sum | cut -d ' ' -f 1
}

copy() {
    crowbar system-copy "$@"
}

field() {
    python3 -c 'import json, sys
value = json.load(open(sys.argv[1]))
for key in sys.argv[2].split("."):
    value = value.get(key)
print(value)' "$OUT/$1" "$2" 2>/dev/null
}

cores() {
    find /var/log/crowbar-cores -maxdepth 1 -name 'core.*' -printf '%f\n' | sort
}

ticks() {
    wc -c < "$STORE/$id/root/etc/ticks"
}

still() {
    first=$(ticks)
    sleep 1
    [ "$first" -gt 0 ] && [ "$first" = "$(ticks)" ] && echo yes || echo no
}

echo "uid $(id -u)"
real > "$OUT/before"
echo "read $(wc -l < "$OUT/before")"

copy create --json > "$OUT/made"
echo "create-rc $?"
id=$(field made id)
echo "holds $(field made holds)"
echo "unreadable $(field made left_out.unreadable)"
echo "shadow $([ -e "$STORE/$id/root/etc/shadow" ] && echo copied || echo left-out)"

copy run "$id" --json -- sh -c 'id -u; echo tried >> /etc/hosts; rm /etc/hostname; mkdir /usr/tried; useradd tried && echo account' > "$OUT/ran"
echo "run-rc $?"
echo "run-status $(field ran exit_status)"
echo "run-said $(field ran stdout | xargs)"
copy run "$id" --json -- sh -c 'cat /etc/hosts | tail -n 1; ls /home /root /run | wc -w; grep -c : /proc/net/dev; exit 9' > "$OUT/failed"
echo "fail-rc $?"
echo "fail-status $(field failed exit_status)"
echo "fail-said $(field failed stdout | sed 's/:$//' | xargs)"

copy run "$id" --json -- sh -c 'xbps-remove -y tree > /dev/null || exit; command -v tree || echo gone' > "$OUT/package"
echo "package $(field package exit_status) $(field package stdout | xargs) $(command -v tree > /dev/null && echo kept)"

copy changes "$id" --json > "$OUT/changes"
echo "changes-rc $?"
copy changes "$id" --json > "$OUT/again"
echo "digest $(field changes digest) $(field again digest)"
python3 - "$OUT/changes" <<'PY'
import json
import sys

changes = {change["path"]: change for change in json.load(open(sys.argv[1]))["changes"]}
hosts, name = changes["/etc/hosts"], changes["/etc/hostname"]
real = open("/etc/hosts").read()
print("hosts", hosts["before"]["text"] == real and hosts["after"]["text"] == real + "tried\n")
print("hostname", name["change"], name["before"]["text"] == open("/etc/hostname").read() and "after" not in name)
print("account", "reason" in changes["/etc/passwd"], "reason" in changes["/usr/tried"])
PY

cores > "$OUT/cores"
echo "cores-seen $([ -s "$OUT/cores" ] && echo yes || echo no)"
copy run "$id" --json -- sh -c 'ln -s /bin/sh /tmp/copy-crash
/tmp/copy-crash -c "kill -s SEGV \$\$"; echo $?
ulimit -c 0; /tmp/copy-crash -c "kill -s SEGV \$\$"; echo $?' > "$OUT/crashed"
echo "crashed $(field crashed stdout | xargs)"
sleep 3
echo "cores-added $(cores | comm -13 "$OUT/cores" - | wc -l)"

BUSY="setsid sh -c 'while :; do echo tick >> /etc/ticks; sleep 0.1; done' & sleep 60"
for signal in TERM KILL; do
    : > "$STORE/$id/root/etc/ticks"
    crowbar system-copy run "$id" --json -- sh -c "$BUSY" > /dev/null 2>&1 &
    runner=$!
    waited=0
    while [ "$(ticks)" -eq 0 ] && [ "$waited" -lt 100 ]; do
        sleep 0.1
        waited=$((waited + 1))
    done
    [ "$signal" = KILL ] && sleep 1
    kill -s "$signal" "$runner"
    wait "$runner"
    echo "stopped-$signal $(still)"
done

unshare --user --map-root-user sh -c 'echo 0 > /proc/sys/user/max_user_namespaces && exec "$@"' sh \
    crowbar system-copy run "$id" -- sh -c 'echo ran > /etc/unisolated' 2> "$OUT/refused"
echo "unisolated-rc $?"
echo "unisolated-said $(grep -c 'Isolation is unavailable' "$OUT/refused")"
echo "unisolated-ran $(find "$STORE/$id/root/etc/unisolated" /etc/unisolated 2>/dev/null | wc -l)"

crowbar system-copy create --json > /dev/null 2>&1 &
maker=$!
sleep 0.5
kill -s KILL "$maker"
wait "$maker"
copy list --json > "$OUT/list"
echo "listed $(python3 -c 'import json, sys; print(len(json.load(open(sys.argv[1]))["copies"]))' "$OUT/list")"

copy discard "$id" --json > /dev/null
echo "discard-rc $?"
echo "left $(find "$STORE" -mindepth 1 ! -name lock | wc -l)"
echo "processes $(for process in $(pgrep -u "$(id -u)" -x bwrap); do
    grep -a -o -m 1 system-copies "/proc/$process/cmdline" 2>/dev/null
done | wc -l)"
real > "$OUT/after"
echo "same $(cmp -s "$OUT/before" "$OUT/after" && echo yes || echo no)"
rm -rf "$OUT"
