#!/usr/bin/env python3
"""What a second Chromium start does while the person's own runs (#545).

Boots an isolated copy of the image Base's last lab build left, starts
Fulcrum on a TTY as the compositor check does, and with Lever's tree driver
holding Lever's connection, starts:

1. the person's Chromium, with its default profile, as the launcher starts it;
2. a second Chromium on a thread's socket, same profile, with the flag;
3. a second Chromium on a thread's socket, its own --user-data-dir, the flag;
4. a third on that thread's socket with the thread's profile again;
5. a Chromium on a thread's socket with the person's profile while the
   person's process is stopped, so its singleton cannot answer.

It records which process each window belongs to, which socket it came in on,
the processes' command lines, and what the tree driver reads of each.

It ran on December 5, 2026, from `.lab/chromium-experiment/experiment.py` in a
checkout, after `base/void_base.py build --lab-account`; its log is
`chromium-experiment.log` beside it. To run it again, copy it there: it finds
`lab/void/` two directories up.
"""
import json
import shlex
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "lab/void"))

import compositor_check as cc  # noqa: E402
import guest  # noqa: E402

PAGE = "'data:text/html,<title>{t}</title><h1>{t} heading</h1><button>{t} button</button>'"


def main():
    vm = guest.Guest.create(Path(__file__).resolve().parent / "runs", "crowbaros-chromium-experiment")
    ev = cc.Evidence(vm)
    ev.log(f"commit {vm.revision} dirty={vm.dirty}")
    try:
        vm.start()
        vm.wait_ssh()
        run(ev)
    except BaseException as error:  # noqa: BLE001
        ev.check("the run finished", False, repr(error))
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            ev.log("== compositor log (thread socket and window lines)")
            for line in ev.compositor_log().splitlines():
                if "frame drawn" not in line and ("thread" in line or "window" in line or "client" in line):
                    ev.log(f"    {line}")
            vm.stop()
        if not ev.failed():
            vm.discard_disk()
        ev.log(ev.summary())
        ev.log(f"log: {ev.path}")
        ev.close()


def run(ev):
    vm = ev.vm
    cc.stop_desktop_services(ev)
    ev.run(f"install -d -o {cc.COMPOSITOR} -g {cc.COMPOSITOR} -m 700 /run/user/1000; "
           "install -d -m 755 /run/crowbar; "
           f"install -d -o {cc.COMPOSITOR} -g {cc.SHELL} -m 2750 {cc.SHELL_DIR}; "
           f"install -d -o {cc.COMPOSITOR} -g {cc.PERSON} -m 2750 {cc.APPS_DIR}; "
           f"install -d -o {cc.COMPOSITOR} -g {cc.PERSON} -m 2750 {cc.AGENT_DIR}; "
           f"install -d -o {cc.COMPOSITOR} -g {cc.PERSON} -m 2750 {cc.AGENT_THREADS_DIR}; "
           f"install -d -o {cc.COMPOSITOR} -g root -m 0700 {cc.ROOT_HELPER_DIR}")
    ev.run(f"openvt -c 2 -s -f -- {cc.AS_COMPOSITOR} sh -c "
           f"'exec crowbar-compositor --backend tty --shell-socket {cc.SHELL_SOCKET} --shell-uid {cc.SHELL_UID} "
           f"--shell-control-socket {cc.CONTROL_SOCKET} --apps-socket {cc.APPS_SOCKET} --apps-uid {cc.PERSON_UID} "
           f"--agent-wayland-socket {cc.AGENT_WAYLAND_SOCKET} "
           f"--person-actions-socket {cc.PERSON_ACTIONS_SOCKET} --thread-cgroups /crowbar-lever/threads "
           f"--root-helper-socket {cc.ROOT_HELPER_SOCKET} --root-helper-uid 0 "
           ">/tmp/compositor.log 2>&1'")
    up = cc.wait_for(ev, "the compositor", lambda: "compositor is up" in ev.compositor_log())
    ev.check("the compositor starts", bool(up))
    ev.run("sv up crowbar-launcher")
    cc.wait_for(ev, "the accessibility bus", lambda: vm.ssh(
        f"test -S /run/user/{cc.PERSON_UID}/at-spi/bus && echo up", check=False).stdout.strip())
    ev.run("chromium --version; ls -l /usr/local/bin/chromium; cat /usr/local/bin/chromium")

    def driver(command):
        code = ("import socket, sys\ns = socket.socket(socket.AF_UNIX)\ns.settimeout(20)\n"
                f"s.connect('{cc.TREE_DRIVER_SOCK}')\ns.sendall((sys.argv[1] + '\\n').encode())\n"
                "print(s.makefile('rb').readline().decode().strip())\n")
        out = vm.ssh(f"python3 -c {shlex.quote(code)} {shlex.quote(command)}", check=False, timeout=60).stdout
        try:
            return json.loads(out.strip())
        except ValueError:
            return {"ok": False, "error": out}

    def snapshot():
        out = ev.vm.ssh(f"chpst -u {cc.SHELL}:{cc.SHELL} {guest.ask_fulcrum(cc.CONTROL_SOCKET, '{\"op\":\"snapshot\"}', timeout=10)}",
                        check=False).stdout
        try:
            return json.loads(out.strip())
        except ValueError:
            return {}

    def windows():
        return [(w.get("id"), w.get("title"), w.get("thread"), w.get("workspace")) for w in snapshot().get("windows", [])]

    def chromiums():
        return ev.run("for p in $(pgrep -x chromium); do "
                      "if ! tr '\\0' ' ' </proc/$p/cmdline | grep -q -- '--type='; then "
                      "echo PID $p: $(tr '\\0' ' ' </proc/$p/cmdline); "
                      "echo '   ' WAYLAND_DISPLAY=$(tr '\\0' '\\n' </proc/$p/environ | sed -n 's/^WAYLAND_DISPLAY=//p'); fi; done",
                      check=False)

    def brief(reply):
        if not reply.get("ok"):
            return json.dumps(reply)[:600]
        nodes = reply.get("nodes") or []
        return f"{len(nodes)} nodes: " + "; ".join(f"{n['role']} {n['name']!r}" for n in nodes[:25])

    ev.run(f"rm -f {cc.TREE_DRIVER_SOCK}; cd /tmp && setsid -f {cc.AS_LAUNCHED_APP} /usr/local/bin/crowbar-lever "
           f"tree-driver {cc.AGENT_WAYLAND_SOCKET} {cc.TREE_DRIVER_SOCK} </dev/null >/tmp/tree-driver.out 2>&1; true")
    cc.wait_for(ev, "tree driver", lambda: "tree driver ready" in vm.ssh("cat /tmp/tree-driver.out", check=False).stdout)
    sock_a = driver("socket t-a").get("path", "")
    sock_b = driver("socket t-b").get("path", "")
    ev.log(f"thread sockets: t-a {sock_a}  t-b {sock_b}")

    def title_shown(title, timeout=60):
        return cc.wait_for(ev, title, lambda: any(title in (w[1] or "") for w in windows()), timeout=timeout)

    # 1. The person's own, with the default profile, as the launcher starts it.
    ev.log("\n== 1. the person's Chromium, default profile, on the apps' socket")
    ev.run(f"cd /tmp && setsid -f {cc.AS_LAUNCHED_APP} chromium {PAGE.format(t='Person Page')} "
           "</dev/null >/tmp/c1.out 2>&1; true")
    ev.check("the person's Chromium opens", bool(title_shown("Person Page")))
    ev.log("windows: " + json.dumps(windows()))
    chromiums()

    # 2. Same profile, on thread t-a's socket, with the flag.
    ev.log("\n== 2. a thread's start, same (default) profile, on t-a's socket, with the flag")
    out = ev.run(f"cd /tmp && {cc.AS_LAUNCHED_APP} env WAYLAND_DISPLAY={shlex.quote(sock_a)} CROWBAR_THREAD_ID=t-a "
                 f"timeout 30 chromium --force-renderer-accessibility {PAGE.format(t='Thread Same Profile')}; "
                 "echo exit=$?", check=False)
    ev.log("second start said: " + out.strip().replace("\n", " | "))
    shown = title_shown("Thread Same Profile", timeout=20)
    ev.log("windows: " + json.dumps(windows()))
    chromiums()
    win = next((w for w in windows() if "Thread Same Profile" in (w[1] or "")), None)
    ev.check("with the person's profile, the thread's start becomes a window of the person's process, not the thread's",
             bool(shown) and win is not None and win[2] in (None, ""), json.dumps(win))

    # 3. Its own profile, on t-a's socket, with the flag.
    ev.log("\n== 3. a thread's start with --user-data-dir of its own, on t-a's socket, with the flag")
    ev.run(f"cd /tmp && setsid -f {cc.AS_LAUNCHED_APP} env WAYLAND_DISPLAY={shlex.quote(sock_a)} CROWBAR_THREAD_ID=t-a "
           f"chromium --user-data-dir=/tmp/profile-t-a --force-renderer-accessibility "
           f"{PAGE.format(t='Thread Own Profile')} </dev/null >/tmp/c3.out 2>&1; true")
    shown = title_shown("Thread Own Profile")
    ev.log("windows: " + json.dumps(windows()))
    chromiums()
    win = next((w for w in windows() if "Thread Own Profile" in (w[1] or "")), None)
    ev.check("with its own profile, the thread's start is a process of its own, its window the thread's in workspace 0",
             bool(shown) and win is not None and win[2] == "t-a" and win[3] == 0, json.dumps(win))
    if win:
        tree = cc.wait_for(ev, "the page in the tree", lambda: (lambda r: r if any(
            n["name"] == "Thread Own Profile button" for n in r.get("nodes") or []) else None)(
            driver(f"read t-a {win[0]}")), timeout=40)
        reply = tree or driver(f"read t-a {win[0]}")
        ev.log("tree: " + brief(reply))
        ev.check("the thread reads the page's content in its own Chromium's tree, with no share", bool(tree))
    person = next((w for w in windows() if "Person Page" in (w[1] or "")), None)
    if person:
        ev.log("person's window read by t-a (no share): " + brief(driver(f"read t-a {person[0]}")))

    # 4. The thread's own profile again: the thread's process takes it.
    ev.log("\n== 4. the thread starts its Chromium again, same own profile")
    out = ev.run(f"cd /tmp && {cc.AS_LAUNCHED_APP} env WAYLAND_DISPLAY={shlex.quote(sock_a)} CROWBAR_THREAD_ID=t-a "
                 f"timeout 30 chromium --user-data-dir=/tmp/profile-t-a --force-renderer-accessibility "
                 f"{PAGE.format(t='Thread Again')}; echo exit=$?", check=False)
    ev.log("second start said: " + out.strip().replace("\n", " | "))
    shown = title_shown("Thread Again", timeout=20)
    win = next((w for w in windows() if "Thread Again" in (w[1] or "")), None)
    ev.check("a second start with the thread's profile is a window of the thread's process, on its socket",
             bool(shown) and win is not None and win[2] == "t-a", json.dumps(win))
    chromiums()

    # 4b. Another thread, t-b, using t-a's profile: lands on t-a's process.
    ev.log("\n== 4b. thread t-b starts with t-a's profile")
    out = ev.run(f"cd /tmp && {cc.AS_LAUNCHED_APP} env WAYLAND_DISPLAY={shlex.quote(sock_b)} CROWBAR_THREAD_ID=t-b "
                 f"timeout 30 chromium --user-data-dir=/tmp/profile-t-a --force-renderer-accessibility "
                 f"{PAGE.format(t='Other Thread')}; echo exit=$?", check=False)
    ev.log("start said: " + out.strip().replace("\n", " | "))
    title_shown("Other Thread", timeout=20)
    win = next((w for w in windows() if "Other Thread" in (w[1] or "")), None)
    ev.check("a profile shared by two threads hands the second thread's window to the first thread",
             win is not None and win[2] == "t-a", json.dumps(win))

    # 5. One profile, two processes: stop the person's process so its
    # singleton cannot answer, then start on t-b's socket with its profile.
    ev.log("\n== 5. one profile, a second process: the person's process stopped")
    main_pid = ev.run("for p in $(pgrep -x chromium); do tr '\\0' ' ' </proc/$p/cmdline | grep -q -- '--type=' "
                      "|| { tr '\\0' ' ' </proc/$p/cmdline | grep -q user-data-dir || echo $p; }; done | head -1",
                      check=False).strip()
    ev.log(f"person's browser process: {main_pid}")
    if main_pid:
        ev.run(f"kill -STOP {main_pid}")
        started = time.time()
        out = ev.run(f"cd /tmp && {cc.AS_LAUNCHED_APP} env WAYLAND_DISPLAY={shlex.quote(sock_b)} CROWBAR_THREAD_ID=t-b "
                     f"timeout 90 chromium --force-renderer-accessibility {PAGE.format(t='Second Process')}; "
                     "echo exit=$?", check=False)
        ev.log(f"after {time.time() - started:.0f}s the start said: " + out.strip().replace("\n", " | "))
        chromiums()
        ev.log("windows: " + json.dumps(windows()))
        ev.run(f"kill -CONT {main_pid}")
        ev.check("with one profile, no second process opens a window on another socket",
                 not any("Second Process" in (w[1] or "") and w[2] == "t-b" for w in windows()))
    ev.run("ls -la /home/crowbar/.config/chromium/ | grep Singleton; ls -la /tmp | grep -i chromium", check=False)
    ev.run("tail -20 /tmp/c1.out /tmp/c3.out", check=False)


if __name__ == "__main__":
    sys.exit(main())
