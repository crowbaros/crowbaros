#!/bin/sh
# Guest script for the boot checks of the person's keyring (ADR 0041). Each
# check runs it as root and then one of its steps, in order:
#
#   before     before any unlock: no keyring, and no secret anyone can read
#   unlock     the person gets a check password of their own, which the
#              unlock helper, sent it as the shell sends it, makes the
#              keyring with; a secret stored through libsecret reads back
#   restart    the keyring's daemon is killed, the one the bus starts in its
#              place is locked, and the unlock helper unlocks it again, with
#              no prompt
#   differ     with a login password that is not the keyring's, the desktop
#              unlocks and the helper logs that the keyring stayed locked
#   passwd     `passwd` as the person gives the keyring their new password,
#              the lab's again, and locking the desktop leaves it unlocked
#   hidden     after all of that, the check password is in no process's
#              arguments and no log
#
# The check password is random, so it can be looked for, and it is kept in
# FILE, root's alone, and handed on through standard input or a pipe, never
# in a command's arguments; the last steps keep it in CHECK_FILE once FILE
# holds the lab's. Each step prints `label value` lines.

PERSON_UID="${PERSON_UID:-1003}"
LAB_PASSWORD="${LAB_PASSWORD:-crowbar}"
FILE=/run/crowbar-keyring-check
CHECK_FILE=/run/crowbar-keyring-check.password
LOG=/var/log/crowbar-unlock.log
SECRET=stored-by-the-boot-check

u=$(getent passwd "$PERSON_UID" | cut -d: -f1)
h=$(getent passwd "$PERSON_UID" | cut -d: -f6)

# A program as the person, in the environment the launcher gives apps.
app() { chpst -u "$u" /usr/local/bin/crowbar-launcher as-app "$@"; }

# `true` or `false` as the session bus says the login keyring is locked, or
# nothing. The bus starts the keyring's daemon on demand to answer.
locked() {
    app dbus-send --session --print-reply --reply-timeout=5000 --dest=org.freedesktop.secrets \
        /org/freedesktop/secrets/collection/login org.freedesktop.DBus.Properties.Get \
        string:org.freedesktop.Secret.Collection string:Locked 2>/dev/null |
        awk '$1 == "variant" {print $3}'
}

# The process that holds the secret store's name on the bus, or nothing.
daemon() {
    app dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
        org.freedesktop.DBus.GetConnectionUnixProcessID string:org.freedesktop.secrets 2>/dev/null |
        awk '$1 == "uint32" {print $2}'
}

# The secret the checks store, as an app reads it through libsecret.
lookup() { app timeout 20 secret-tool lookup crowbaros keyring-check 2>/dev/null; }

# Sends the password in FILE to the unlock helper as the shell's account,
# the way the lock screen does, and waits for the helper's word on the
# keyring, which comes after its answer. Prints that word only if a new one
# came.
unlock() {
    n=$(grep -c '^KEYRING ' "$LOG")
    chpst -u crowbar-shell python3 -c '
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(15)
s.connect("/run/crowbar-unlock/socket")
s.sendall(json.dumps({"password": sys.stdin.read()}).encode() + b"\n")
print("reply", s.makefile().readline().strip())
' < "$FILE"
    t=$(($(date +%s) + 30))
    until [ "$(grep -c '^KEYRING ' "$LOG")" -gt "$n" ]; do
        [ "$(date +%s)" -ge "$t" ] && break
        sleep 0.2
    done
    [ "$(grep -c '^KEYRING ' "$LOG")" -gt "$n" ] && echo "keyring $(grep '^KEYRING ' "$LOG" | tail -n 1)"
}

# Kills the keyring's daemon, as a crash would, and waits until it is gone.
kill_daemon() {
    d=$(daemon)
    [ -n "$d" ] && kill "$d"
    t=$(($(date +%s) + 10))
    while [ -n "$d" ] && [ -e "/proc/$d" ] && [ "$(date +%s)" -lt "$t" ]; do sleep 0.2; done
}

# Sets the person's login password to what the file holds, as root may: a
# hash from libcrypt, as /etc/shadow keeps it. Void's PAM leaves a plain
# `chpasswd` to pam_permit, which changes nothing.
set_password() {
    hash=$(python3 -c '
import base64, ctypes, os, sys
crypt = ctypes.CDLL("libcrypt.so.1").crypt
crypt.restype = ctypes.c_char_p
crypt.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
salt = "$6$" + base64.b64encode(os.urandom(12), b"./").decode()
print(crypt(sys.stdin.buffer.read(), salt.encode()).decode())
' < "${1:-$FILE}")
    case "$hash" in
        '$6$'*) printf '%s:%s\n' "$u" "$hash" | chpasswd -e ;;
        *) return 1 ;;
    esac
}

step_before() {
    secret=$(lookup)
    echo "lookup $?"
    echo "secret $secret"
    echo "keyrings $(ls "$h/.local/share/keyrings" 2>/dev/null | grep -c '\.keyring$')"
    echo "unlocks $(grep -c '^KEYRING ' "$LOG")"
}

step_unlock() {
    (umask 077; head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$FILE")
    set_password
    echo "password $?"
    unlock
    echo "locked $(locked)"
    printf '%s' "$SECRET" | app timeout 20 secret-tool store --label='CrowbarOS boot check' crowbaros keyring-check
    echo "store $?"
    echo "lookup $(lookup)"
    stat -c 'file %U %a' "$h/.local/share/keyrings/login.keyring"
    d=$(daemon)
    echo "daemon-uid $(awk '/^Uid:/ {print $2}' "/proc/$d/status")"
    echo "daemon $(tr '\0' ' ' < "/proc/$d/cmdline")"
}

step_restart() {
    before=$(daemon)
    kill_daemon
    echo "restarted-locked $(locked)"
    after=$(daemon)
    [ -n "$after" ] && [ "$after" != "$before" ] && echo "restarted yes"
    unlock
    echo "locked $(locked)"
    echo "lookup $(lookup)"
    echo "prompts $(grep -c 'Prompter' /var/log/crowbar-launcher.log)"
    echo "activations $(grep -c "Activating service name='org.freedesktop.secrets'" /var/log/crowbar-launcher.log)"
}

step_differ() {
    # The login's password becomes the lab's, and the keyring's stays the
    # check password.
    (umask 077; printf '%s' "$LAB_PASSWORD" > "$FILE.lab")
    set_password "$FILE.lab"
    kill_daemon
    mv "$FILE" "$FILE.keyring" && mv "$FILE.lab" "$FILE"
    unlock
    echo "locked $(locked)"
    # Back to the check password for both, for the next step.
    mv "$FILE.keyring" "$FILE"
    set_password
}

step_passwd() {
    # The person changes their password from the check's to the lab's, as
    # at a terminal: the old one, then the new one twice.
    { cat "$FILE"; printf '\n%s\n%s\n' "$LAB_PASSWORD" "$LAB_PASSWORD"; } |
        su -l "$u" -c passwd >/dev/null 2>&1
    echo "passwd $?"
    mv "$FILE" "$CHECK_FILE"
    (umask 077; printf '%s' "$LAB_PASSWORD" > "$FILE")
    kill_daemon
    echo "restarted-locked $(locked)"
    unlock
    echo "lookup $(lookup)"
    /usr/local/bin/crowbar-unlock lock
    echo "lock $?"
    echo "locked-after-lock $(locked)"
}

step_hidden() {
    python3 -c '
import os, sys
password = sys.stdin.read().encode()
arguments = 0
for pid in filter(str.isdigit, os.listdir("/proc")):
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as f:
            arguments += password in f.read()
    except OSError:
        pass
logs = files = 0
for root, _, names in os.walk("/var/log"):
    for name in names:
        try:
            with open(os.path.join(root, name), "rb") as f:
                logs += password in f.read()
                files += 1
        except OSError:
            pass
print("length", len(password))
print("arguments", arguments)
print("logs", logs)
print("files", int(files > 0))
' < "$CHECK_FILE"
    rm -f "$FILE" "$CHECK_FILE"
}
