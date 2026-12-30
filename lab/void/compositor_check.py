#!/usr/bin/env python3
"""Checks the CrowbarOS compositor on a TTY in a copy of Base's image.

The compositor, Fulcrum, is built from compositor/ by Base's build
(`base/void_base.py build --lab-account`). The log names the commit, and says
when the build had changes that were not committed.

Run: lab/void/compositor_check.py
It builds Base's image, boots an isolated copy under UEFI, stops Base's
boot-time desktop services, and starts the compositor on virtual terminal 2
as its own user with debug logging. Clients reach it the two ways it allows:
the shell's user connects to the shell's socket and its control
channel, and every app connects to the apps' socket as the person's account
(the lab account `crowbar`, UID 1003). The check drives the guest from
outside: keys and the pointer through QEMU, a second monitor plugged in
through QEMU, and questions asked by `wayland-info` and the probe inside the
guest. Everything it runs and sees goes to an evidence log in
.lab/void-compositor-checks/<run>/.
"""
import argparse
import json
import re
import shlex
import subprocess
import time

import evidence
import guest

void_base = guest.void_base

COMPOSITOR, SHELL = "crowbar-compositor", "crowbar-shell"
PERSON = void_base.LAB_ACCOUNT["name"]
SHELL_UID, PERSON_UID = 1001, void_base.PERSON_UID
COMPOSITOR_BINARIES = ("crowbar-compositor", "crowbar-probe", "crowbar-tree-driver", "crowbaros-calc")
DESKTOP_SERVICES = (
    "crowbar-shell", "crowbar-compositor", "crowbar-launcher",
    "crowbar-unlock", "crowbar-ctrl-alt-del", "crowbar-lever",
)
# Per-socket directories restrict traversal to the compositor and that socket's account.
SHELL_SOCKET = "/run/crowbar/compositor-shell/wayland"
CONTROL_SOCKET = "/run/crowbar/compositor-shell/control"
APPS_SOCKET = "/run/crowbar-apps/wayland-0"
AGENT_WAYLAND_SOCKET = "/run/crowbar/compositor-agent/wayland"
# Placed beside APPS_SOCKET so the person's account can reach it as on Base.
PERSON_ACTIONS_SOCKET = "/run/crowbar-apps/actions"
ROOT_HELPER_SOCKET = "/run/crowbar/compositor-root-helper/compositor"
SHELL_DIR, APPS_DIR, AGENT_DIR, ROOT_HELPER_DIR = (
    path.rsplit("/", 1)[0]
    for path in (SHELL_SOCKET, APPS_SOCKET, AGENT_WAYLAND_SOCKET, ROOT_HELPER_SOCKET)
)
AGENT_THREADS_DIR = f"{AGENT_DIR}/threads"
# Force seatd because Void's libseat includes elogind (absent here), and log each drawn frame.
AS_COMPOSITOR = (f"chpst -u {COMPOSITOR}:{COMPOSITOR}:_seatd env HOME=/home/{COMPOSITOR} "
                 "XDG_RUNTIME_DIR=/run/user/1000 LIBSEAT_BACKEND=seatd "
                 "FULCRUM_LOG=debug")
AS_SHELL = f"chpst -u {SHELL}:{SHELL} env HOME=/home/{SHELL} WAYLAND_DISPLAY={SHELL_SOCKET}"
AS_APP = f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON}"
AS_CLIENT = f"{AS_APP} WAYLAND_DISPLAY={APPS_SOCKET}"

# Client global sets matching compositor/src/policy.rs and compositor/tests/suite/table.rs (guest supports dmabuf + syncobjs).
EVERY_CLIENT = {"crowbar_app_tree_v1", "org_kde_kwin_server_decoration_manager", "wl_compositor", "wl_data_device_manager", "wl_output", "wl_seat", "wl_shm",
                "wl_subcompositor", "wp_cursor_shape_manager_v1", "wp_fractional_scale_manager_v1",
                "zwlr_screencopy_manager_v1", "wp_presentation", "wp_viewporter", "xdg_activation_v1", "xdg_wm_base",
                "zwp_idle_inhibit_manager_v1", "zwp_pointer_gestures_v1",
                "zwp_primary_selection_device_manager_v1", "zxdg_decoration_manager_v1", "zxdg_exporter_v2", "zxdg_importer_v2",
                "zxdg_output_manager_v1"}
GPU = {"wp_linux_drm_syncobj_manager_v1", "zwp_linux_dmabuf_v1"}
IDLE_ART_ROW = {"wl_compositor", "wl_output", "wl_shm", "wl_subcompositor", "wp_fractional_scale_manager_v1",
                "wp_presentation", "wp_viewporter", "xdg_wm_base", "zxdg_decoration_manager_v1",
                "zxdg_output_manager_v1"} | GPU
APP_ROW = EVERY_CLIENT | GPU
SHELL_ALONE = {"zwlr_layer_shell_v1"}
LEVER_ROW = {"crowbar_agent_manager_v1", "crowbar_agent_context_v1", "crowbar_agent_tree_bridge_v1"}
PERSON_ACTIONS_ROW = {"crowbar_windows_v1"}
CAPTURE_AND_AGENT = {
    "ext_foreign_toplevel_list_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "crowbar_recorder_source_manager_v1",
    "crowbar_agent_manager_v1",
    "crowbar_agent_context_v1",
    "crowbar_agent_ops_v1",
    "crowbar_agent_tree_bridge_v1",
    "crowbar_windows_v1",
    # Thread-only virtual input and wlr window list; refused to apps and shell.
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
}
APPS_REFUSED_EXPECTED = {"zwlr_layer_shell_v1", "ext_session_lock_manager_v1",
                         "wp_security_context_manager_v1"} | CAPTURE_AND_AGENT
SHELL_REFUSED_EXPECTED = {"wp_security_context_manager_v1"} | CAPTURE_AND_AGENT

ASK_CONTROL = guest.ask_fulcrum(CONTROL_SOCKET, '{"op":"snapshot"}')


def _policy_list(const_name, expected):
    """Read a refused-globals list from compositor/src/policy.rs and check it matches."""
    source = (guest.ROOT / "compositor/src/policy.rs").read_text()
    row = re.search(rf"pub const {const_name}: &\[&str\] = &\[(.*?)\];", source, re.S)
    names = re.findall(r'"([a-z0-9_]+)"', row.group(1)) if row else []
    if set(names) != expected:
        raise RuntimeError(
            f"compositor/src/policy.rs {const_name} is {names}, not {sorted(expected)}"
        )
    return names


def apps_refused():
    """What an app is refused, read from the source of the compositor that was built."""
    return _policy_list("APPS_REFUSED", APPS_REFUSED_EXPECTED)


def shell_refused():
    """What the shell is refused, read from the source of the compositor that was built."""
    return _policy_list("SHELL_REFUSED", SHELL_REFUSED_EXPECTED)


class Evidence:
    def __init__(self, vm):
        self.vm = vm
        stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
        self.stamp = stamp
        self.path = vm.work / f"compositor-{stamp}.log"
        self.evidence = evidence.EvidenceLog(self.path, separator=" - ")
        self.stream = self.evidence.stream

    @property
    def results(self):
        return self.evidence.results

    def log(self, text=""):
        self.evidence.log(text)

    def run(self, command, check=True):
        self.log(f"guest$ {command}")
        result = self.vm.ssh(command, check=False)
        for line in (result.stdout + result.stderr).rstrip().splitlines():
            self.log(f"    {line}")
        if check and result.returncode != 0:
            raise RuntimeError(f"guest command failed ({result.returncode}): {command}")
        return result.stdout

    def check(self, name, ok, detail=""):
        return self.evidence.check(name, ok, detail)

    def failed(self):
        return self.evidence.failed()

    def summary(self, not_evidence=False):
        return self.evidence.summary(not_evidence=not_evidence)

    def close(self):
        self.evidence.close()

    def compositor_log(self):
        return self.vm.ssh("cat /tmp/compositor.log 2>/dev/null", check=False).stdout


def wait_for(ev, what, probe, timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        found = probe()
        if found:
            return found
        time.sleep(0.5)
    ev.log(f"timed out waiting for {what}")
    return None



def interfaces(text):
    return set(re.findall(r"^interface: '([^']+)'", text, re.M))


def exactly(ev, who, seen, wanted):
    ev.check(f"{who} is offered exactly the policy's list", seen == wanted,
             "differs in: " + ", ".join(sorted(seen ^ wanted)) if seen != wanted else "")


def any_running(status):
    """Whether `sv status` shows a service or its finish script running. Its
    log service runs on after the service is down, and is reported after it
    on the same line, so only each line's first word counts."""
    return any(line.startswith(("run:", "finish:")) for line in status.splitlines())


def stop_desktop_services(ev):
    """Stop Base's boot-time desktop services and clear their runtime sockets,
    so this check starts Fulcrum alone on TTY 2 with debug logging."""
    vm = ev.vm
    services = " ".join(DESKTOP_SERVICES)
    ev.run(f"sv down {services}")
    ev.run("pids=$(pidof crowbar-compositor crowbaros-shell 2>/dev/null || true); "
           "[ -n \"$pids\" ] && kill $pids || true; "
           "pkill -f '/usr/local/bin/crowbar-(shell-connect|launcher|unlock|ctrl-alt-del)' || true")
    stopped = wait_for(
        ev, "Base's desktop services to stop",
        lambda: (not any_running(vm.ssh(f"sv status {services}", check=False).stdout)
                 and not vm.ssh("pidof crowbar-compositor crowbaros-shell", check=False).stdout.strip()),
    )
    if not stopped:
        raise RuntimeError("Base's boot-time desktop services did not stop")
    ev.run("rm -rf /run/crowbar-trusted /run/crowbar-apps /run/crowbar-launch "
           "/run/crowbar-displays /run/crowbar-unlock /run/crowbar-ctrl-alt-del "
           f"/run/user/1000 /run/user/{SHELL_UID} /run/user/{PERSON_UID}")


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    parser.add_argument("--trees", action="store_true", help="check just the window trees and their actions after startup")
    args = parser.parse_args()
    void_base.preflight(vm=True, build=True)
    vm = guest.Guest.create(guest.ROOT / ".lab/void-compositor-checks", "crowbaros-compositor-check")
    ev = Evidence(vm)
    ev.log("# The CrowbarOS compositor on a TTY in Base's image")
    ev.log(f"CrowbarOS commit {vm.revision}"
           + (", with changes that are not committed" if vm.dirty else ""))
    ev.log(f"Evidence and new guest disk: {vm.work}")
    try:
        build_log = vm.work / "build.log"
        if args.build:
            ev.log(f"Building Base's image; output goes to {build_log}")
        else:
            ev.log(guest.NOT_EVIDENCE)
        all_built = guest.build_base(build_log, build=args.build)
        built = {name: all_built[name] for name in COMPOSITOR_BINARIES}
        for name, digest in built.items():
            ev.log(f"binary {name}: sha256 {digest} (" + ("built in Base's Void build root)"
                                                         if args.build else "as the last build left it)"))
        vm.start()
        vm.wait_ssh()
        run_checks(ev, built, trees_only=args.trees)
    except BaseException as error:
        # Record non-Exception aborts (e.g. Ctrl-C) as failures so the run keeps its disk.
        ev.check("the run finished", False, repr(error))
        if not isinstance(error, Exception):
            raise
    finally:
        if vm.running():
            ev.log()
            ev.log("== compositor log, without the line for each frame")
            for line in ev.compositor_log().splitlines():
                if "frame drawn" not in line:
                    ev.log(f"    {line}")
            vm.stop()
        ev.log()
        failed = ev.failed()
        if not args.build:
            ev.log(guest.NOT_EVIDENCE)
        if not failed and not vm.discard_disk():
            ev.log("The guest did not stop, so its disk is kept.")
        ev.log(ev.summary(not_evidence=not args.build))
        ev.log(f"log: {ev.path}")
        ev.close()
    return 1 if failed else 0


def check_screencopy(ev):
    """Drive Void's grim on the apps socket while the probe window is visible."""
    def capture(selection):
        command = f"{AS_CLIENT} timeout 10 grim {selection} -"
        ev.log(f"guest$ {command}")
        return subprocess.run(ev.vm.ssh_args() + [command], capture_output=True, timeout=20)

    def pixels(selection, name):
        result = capture(selection)
        if result.returncode:
            raise RuntimeError(f"grim failed ({result.returncode}): {result.stderr.decode(errors='replace')}")
        image = ev.vm.work / f"grim-{name}.png"
        image.write_bytes(result.stdout)
        return guest.png_pixels(image)

    width, height, rows = pixels("-o Virtual-1", "output")
    sample = rows[100][300:303].hex()
    ev.check("grim captures the visible probe window through the apps socket",
             (width, height, sample) == (1280, 960, "1e6f8c"), f"{width}x{height}, pixel (100,100) #{sample}")

    # Include the background and the window so a crop from the wrong origin fails.
    x, y, w, h = 32, 32, 160, 120
    rw, rh, region = pixels(f"-g '{x},{y} {w}x{h}'", "region")
    expected = [row[3*x:3*(x+w)] for row in rows[y:y+h]]
    ev.check("grim captures the selected region at its output coordinates",
             (rw, rh) == (w, h) and region == expected and expected[0][:3] != rows[100][300:303],
             f"{rw}x{rh} at ({x},{y}), compared every RGB pixel")

    def control(op):
        command = guest.ask_framed(CONTROL_SOCKET, {"op": op}, strict=True)
        return json.loads(ev.run(f"chpst -u {SHELL}:{SHELL} {command}"))

    try:
        if control("lock").get("reply") != "ok" or control("snapshot").get("locked") is not True:
            raise RuntimeError("Fulcrum did not confirm the desktop locked")
        for selection in ("-o Virtual-1", f"-g '{x},{y} {w}x{h}'"):
            result = capture(selection)
            detail = result.stderr.decode(errors="replace").strip()
            ev.check(f"grim refuses {selection} on the locked desktop",
                     result.returncode == 1 and not result.stdout and "failed to copy" in detail.lower(),
                     f"exit {result.returncode}, {len(result.stdout)} bytes, {detail}")
    finally:
        if control("unlock").get("reply") != "ok" or control("snapshot").get("locked") is not False:
            raise RuntimeError("Fulcrum did not confirm the desktop unlocked")


def run_checks(ev, built, trees_only=False):
    vm = ev.vm
    qmp = vm.qmp()
    try:
        ev.log()
        ev.log("== the binaries in the guest are the ones that were built")
        in_guest = ev.run("sha256sum " + " ".join(f"/usr/local/bin/{name}" for name in built))
        ev.check("the guest runs the binaries built above",
                 all(f"{digest}  /usr/local/bin/{name}" in in_guest for name, digest in built.items()))

        ev.log()
        ev.log("== the guest: Void Linux, UEFI, runit, seatd, no systemd")
        ev.run("uname -sr; cat /etc/os-release | head -2")
        ev.run("ps -o pid,user,args -p 1")
        systemd = ev.run("ls /run/systemd 2>&1; pgrep -l 'systemd|elogind' || echo 'no systemd or elogind process'")
        ev.check("no systemd and no elogind in the guest", "no systemd or elogind process" in systemd
                 and "No such file" in systemd)
        ev.check("seatd runs under runit", "run: seatd" in ev.run("sv status seatd"))

        ev.log()
        ev.log("== what the binary links, and the Void package each library comes from")
        linked = ev.run("ldd /usr/local/bin/crowbar-compositor")
        ev.run("for lib in $(ldd /usr/local/bin/crowbar-compositor | awk '$3 ~ /^\\// {print $3}'); do "
               "xbps-query -o \"$(readlink -f $lib)\" | cut -d: -f1; done | sort -u")
        ev.check("the binary's libraries all resolve", "=> /" in linked and "not found" not in linked)

        ev.log()
        ev.log("== stop Base's boot-time desktop services and start Fulcrum on virtual terminal 2")
        stop_desktop_services(ev)
        ev.run(f"install -d -o {COMPOSITOR} -g {COMPOSITOR} -m 700 /run/user/1000; "
               "install -d -m 755 /run/crowbar; "
               f"install -d -o {COMPOSITOR} -g {SHELL} -m 2750 {SHELL_DIR}; "
               f"install -d -o {COMPOSITOR} -g {PERSON} -m 2750 {APPS_DIR}; "
               f"install -d -o {COMPOSITOR} -g {PERSON} -m 2750 {AGENT_DIR}; "
               f"install -d -o {COMPOSITOR} -g {PERSON} -m 2750 {AGENT_THREADS_DIR}; "
               f"install -d -o {COMPOSITOR} -g root -m 0700 {ROOT_HELPER_DIR}")
        # Record inherited FDs before exec so the FD-leak check below excludes launcher-shell descriptors.
        ev.run(f"openvt -c 2 -s -f -- {AS_COMPOSITOR} sh -c "
               f"'echo /proc/$$/fd/* >/tmp/started-with; exec crowbar-compositor --backend tty --shell-socket {SHELL_SOCKET} --shell-uid {SHELL_UID} "
               f"--shell-control-socket {CONTROL_SOCKET} --apps-socket {APPS_SOCKET} --apps-uid {PERSON_UID} "
               f"--agent-wayland-socket {AGENT_WAYLAND_SOCKET} "
               f"--person-actions-socket {PERSON_ACTIONS_SOCKET} --thread-cgroups /crowbar-lever/threads "
               f"--root-helper-socket {ROOT_HELPER_SOCKET} --root-helper-uid 0 "
               ">/tmp/compositor.log 2>&1'")
        up = wait_for(ev, "the compositor", lambda: "compositor is up" in ev.compositor_log())
        log = ev.compositor_log()
        ev.check("the compositor starts on a TTY", up)
        ev.check("the seat comes from seatd", "session opened through seatd" in log)
        ev.check("the display is a DRM device", "DRM device opened" in log)
        ev.check("the first output is up", "output connected name=Virtual-1" in log)
        who = ev.run("cat /sys/class/tty/tty0/active; ls -l /run/seatd.sock; "
                     f"ps -o uid=,tty=,args= -C crowbar-compositor; id -u {COMPOSITOR}; getent group _seatd")
        ev.check("the compositor runs as its own user, the only member of _seatd",
                 re.search(r"^\s*1000\s+tty2\s+crowbar-compositor ", who, re.M) and re.search(r"^1000$", who, re.M)
                 and re.search(rf"^_seatd:[^:]*:\d+:{COMPOSITOR}$", who, re.M))
        if trees_only:
            run_tree_checks(ev, qmp)
            return
        # Linux comm truncates at 15 chars, so pgrep -x misses crowbar-compositor.
        pid = ev.run("pidof crowbar-compositor").strip()
        if not pid.isdigit():
            raise RuntimeError(f"expected one compositor process, found: {pid!r}")
        children = ev.run(f"pgrep -P {pid} || echo 'no child process'")
        ev.check("the compositor started no process", "no child process" in children)
        # Bit 02000000 in fdinfo flags is O_CLOEXEC; seat, DRM, and input FDs are open by now.
        inherited = ev.run(f"cd /proc/{pid} && for fd in fd/*; do "
                           "flags=$(awk '/^flags:/ {print $2}' fdinfo/${fd#fd/}); "
                           "[ $(( 0$flags & 02000000 )) -ne 0 ] || echo INHERITABLE ${fd#fd/} $(readlink $fd); "
                           "done; echo looked at $(ls fd | wc -l) descriptors")
        # Exclude FDs inherited from the launcher shell and openvt's extra TTY descriptor.
        started_with = {path.rsplit("/", 1)[1] for path in ev.run("cat /tmp/started-with").split()}
        kept = [line for line in inherited.splitlines()
                if line.startswith("INHERITABLE") and line.split()[1] not in started_with]
        ev.check("every descriptor the compositor opened on the TTY is close-on-exec",
                 not kept and len(started_with) < 8 and re.search(r"looked at [1-9]\d+ descriptors", inherited),
                 "; ".join(kept))

        ev.log()
        ev.log("== routes around the compositor: input devices and tracing")
        # libinput takes any new uinput device, so an account that can open /dev/uinput could type as the person.
        ev.run("modprobe uinput 2>&1; ls -l /dev/uinput /dev/input/ 2>&1", check=False)
        who = ev.run(f"id {PERSON}", check=False)
        ev.check("the person's account is in neither _seatd nor input",
                 f"({PERSON})" in who and "_seatd" not in who and "input" not in who)
        open_uinput = "sh -c 'test -c /dev/uinput && exec 3<>/dev/uinput && echo OPENED' 2>&1"
        as_root = ev.run(open_uinput, check=False)
        as_client = ev.run(f"{AS_APP} {open_uinput}", check=False)
        ev.check("root can open /dev/uinput and the person's account is refused",
                 "OPENED" in as_root and "OPENED" not in as_client and "Permission denied" in as_client)
        open_events = ("sh -c 'for d in /dev/input/event*; do out=$( (exec 3<$d) 2>&1 ) "
                       "&& echo OPENED $d || echo FAILED $d: $out; done'")
        as_root = ev.run(open_events, check=False).splitlines()
        as_client = ev.run(f"{AS_APP} {open_events}", check=False).splitlines()
        ev.check("root can read every input device and the person's account is refused each one",
                 as_root and all(line.startswith("OPENED /dev/input/event") for line in as_root)
                 and len(as_client) == len(as_root)
                 and all(line.startswith("FAILED") and "Permission denied" in line for line in as_client))
        # Recorded, not checked: Base does not set this yet.
        ev.run("cat /proc/sys/kernel/yama/ptrace_scope 2>&1 || echo 'no Yama ptrace_scope'", check=False)

        ev.log()
        ev.log("== the compositor's sockets: only the apps', Lever manager, and person's actions sockets answer the person's account")
        sockets = ev.run("find / -xdev -type s 2>/dev/null; find /run /tmp /dev -type s 2>/dev/null").split()
        sockets = sorted(set(sockets))
        ours = (SHELL_SOCKET, CONTROL_SOCKET, APPS_SOCKET, AGENT_WAYLAND_SOCKET, ROOT_HELPER_SOCKET,
                PERSON_ACTIONS_SOCKET)
        ev.check("the compositor made its six sockets and no other",
                 all(path in sockets for path in ours)
                 and not ev.run("ls -A /run/user/1000").strip()
                 and not [path for path in sockets if "wayland" in path and path not in ours])
        answered = ev.run("for s in " + " ".join(sockets) + f"; do {AS_APP} WAYLAND_DISPLAY=$s timeout 3 "
                          "crowbar-probe globals >/dev/null 2>&1 && echo ANSWERED $s; done; echo asked", check=False)
        ev.check(f"of the {len(sockets)} sockets on the machine, only the apps', Lever manager, and person's actions sockets answer the person's account",
                 f"ANSWERED {APPS_SOCKET}" in answered
                 and f"ANSWERED {AGENT_WAYLAND_SOCKET}" in answered
                 and f"ANSWERED {PERSON_ACTIONS_SOCKET}" in answered
                 and answered.count("ANSWERED") == 3 and "asked" in answered)
        # Temporarily relax directory permissions to verify Fulcrum's kernel SO_PEERCRED UID check behind them.
        try:
            ev.run(f"chmod o+rx {SHELL_DIR}; chmod o+rw {SHELL_SOCKET} {CONTROL_SOCKET}")
            before = ev.compositor_log().count("refused a peer with the wrong user ID")
            given = ev.run(f"{AS_APP} WAYLAND_DISPLAY={SHELL_SOCKET} timeout 3 crowbar-probe globals 2>&1 "
                           "&& echo ANSWERED; echo asked", check=False)
            control = ev.run(f"{AS_APP} {ASK_CONTROL} 2>&1", check=False)
            theme_request = guest.ask_fulcrum(CONTROL_SOCKET, '{"op":"set_theme","focused":"#112233","unfocused":"#445566","background":"#778899"}')
            app_theme = ev.run(f"{AS_APP} {theme_request} 2>&1", check=False)
        finally:
            ev.run(f"chmod 2750 {SHELL_DIR}; chmod 660 {SHELL_SOCKET} {CONTROL_SOCKET}")
        refused = ev.compositor_log().count("refused a peer with the wrong user ID") - before
        ev.check("given the shell's socket on purpose, an app is refused on its user ID",
                 "ANSWERED" not in given and "asked" in given)
        ev.check("given the shell's control channel on purpose, an app is refused on its user ID",
                 "snapshot" not in control)
        ev.check("an ordinary app cannot set the compositor theme", '"reply":"ok"' not in app_theme)
        ev.check("the compositor logs both refusals", refused >= 2, f"it logged {refused}")
        # Expose APPS_DIR to the shell user as well so SO_PEERCRED refusal is tested for both root and shell.
        try:
            ev.run(f"chmod o+rx {APPS_DIR}; chmod o+rw {APPS_SOCKET}")
            before = ev.compositor_log().count("refused a peer with the wrong user ID")
            others = ev.run(f"for as in '' 'chpst -u {SHELL}:{SHELL}'; do $as env WAYLAND_DISPLAY={APPS_SOCKET} "
                            "timeout 3 crowbar-probe globals >/dev/null 2>&1 && echo ANSWERED \"$as\"; done; echo asked",
                            check=False)
        finally:
            ev.run(f"chmod 2750 {APPS_DIR}; chmod 660 {APPS_SOCKET}")
        refused = ev.compositor_log().count("refused a peer with the wrong user ID") - before
        ev.check("a peer that is not the person, root or the shell, is refused at the apps' socket",
                 "ANSWERED" not in others and "asked" in others and refused >= 2, f"the compositor logged {refused}")
        lever_wl = interfaces(ev.run(f"{AS_APP} WAYLAND_DISPLAY={AGENT_WAYLAND_SOCKET} wayland-info | grep ^interface"))
        exactly(ev, "Lever's manager connection", lever_wl, LEVER_ROW)
        try:
            ev.run(f"chmod o+rx {AGENT_DIR}; chmod o+rw {AGENT_WAYLAND_SOCKET}")
            before = ev.compositor_log().count("refused a peer with the wrong user ID")
            agent_wl_others = ev.run(
                f"for as in '' 'chpst -u {SHELL}:{SHELL}'; do $as env WAYLAND_DISPLAY={AGENT_WAYLAND_SOCKET} "
                "timeout 3 crowbar-probe globals >/dev/null 2>&1 && echo ANSWERED \"$as\"; done; echo asked",
                check=False,
            )
        finally:
            ev.run(f"chmod 2750 {AGENT_DIR}; chmod 660 {AGENT_WAYLAND_SOCKET}")
        refused = ev.compositor_log().count("refused a peer with the wrong user ID") - before
        ev.check("a peer that is not the person, root or the shell, is refused at Fulcrum's Agent Wayland socket",
                 "ANSWERED" not in agent_wl_others and "asked" in agent_wl_others
                 and refused >= 2,
                 f"the compositor logged {refused}")
        person_actions = interfaces(ev.run(f"{AS_APP} WAYLAND_DISPLAY={PERSON_ACTIONS_SOCKET} wayland-info | grep ^interface"))
        exactly(ev, "the person's actions socket", person_actions, PERSON_ACTIONS_ROW)
        try:
            ev.run(f"chmod o+rx {APPS_DIR}; chmod o+rw {PERSON_ACTIONS_SOCKET}")
            before = ev.compositor_log().count("refused a peer with the wrong user ID")
            actions_others = ev.run(
                f"for as in '' 'chpst -u {SHELL}:{SHELL}'; do $as env WAYLAND_DISPLAY={PERSON_ACTIONS_SOCKET} "
                "timeout 3 crowbar-probe globals >/dev/null 2>&1 && echo ANSWERED \"$as\"; done; echo asked",
                check=False,
            )
        finally:
            ev.run(f"chmod 2750 {APPS_DIR}; chmod 660 {PERSON_ACTIONS_SOCKET}")
        refused = ev.compositor_log().count("refused a peer with the wrong user ID") - before
        ev.check("a peer that is not the person, root or the shell, is refused at the person's actions socket",
                 "ANSWERED" not in actions_others and "asked" in actions_others and refused >= 2,
                 f"the compositor logged {refused}")
        try:
            ev.run(f"chmod o+rx {ROOT_HELPER_DIR}; chmod o+rw {ROOT_HELPER_SOCKET}")
            before = ev.compositor_log().count("refused a peer with the wrong user ID")
            ask_probe = guest.ask_fulcrum(
                ROOT_HELPER_SOCKET,
                '{"op":"cancel","id":"none"}',
            )
            rh_non_root = ev.run(
                f"for as in '{AS_APP}' 'chpst -u {SHELL}:{SHELL}'; do "
                f"$as {ask_probe} 2>&1; done; echo asked",
                check=False,
            )
        finally:
            ev.run(f"chmod 0700 {ROOT_HELPER_DIR}; chmod 660 {ROOT_HELPER_SOCKET}")
        refused = ev.compositor_log().count("refused a peer with the wrong user ID") - before
        ev.check("non-root peers are refused at Fulcrum's root-helper ask socket",
                 '"reply":' not in rh_non_root and "asked" in rh_non_root and refused >= 2,
                 f"the compositor logged {refused}")
        rh_roundtrip = ev.run(
            "python3 -c '\n"
            "import socket, struct, json\n"
            f's = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect("{ROOT_HELPER_SOCKET}")\n'
            "def send(obj):\n"
            "    b = json.dumps(obj, separators=(\",\", \":\")).encode()\n"
            "    s.sendall(struct.pack(\">I\", len(b)) + b)\n"
            "def recv():\n"
            "    h = s.recv(4); n = struct.unpack(\">I\", h)[0]; b = b\"\"\n"
            "    while len(b) < n: b += s.recv(n - len(b))\n"
            "    return json.loads(b.decode())\n"
            "send({\"version\": 2}); assert recv() == {\"version\": 2}\n"
            "send({\"op\": \"ask\", \"id\": \"check-1\", \"caller\": \"person\", \"act\": {\"title\": \"Install software\", "
            "\"rows\": [{\"label\": \"Packages\", \"value\": \"tree\", \"machine\": True}]}})\n"
            "send({\"op\": \"cancel\", \"id\": \"check-1\"})\n"
            "print(json.dumps(recv()))\n"
            "'",
            check=False,
        )
        ev.check("root raises and cancels an ask on Fulcrum's root-helper socket using root-owned system fonts",
                 '"reply": "ok"' in rh_roundtrip
                 and bool(re.search(r"loaded [1-9]\d* root-owned system fonts for asks", ev.compositor_log())),
                 rh_roundtrip.strip())
        events_file = "/tmp/compositor-check-asks-events"
        surfaces_before = ev.compositor_log().count("agent surface shown")
        ev.run(f"rm -f {events_file}; touch {events_file}; chown {SHELL}:{SHELL} {events_file}")
        ev.run(
            f"setsid -f chpst -u {SHELL}:{SHELL} timeout 20 python3 -c '\n"
            "import socket, struct, json\n"
            f's = socket.socket(socket.AF_UNIX); s.settimeout(15); s.connect(\"{CONTROL_SOCKET}\")\n'
            "b = json.dumps({\"version\": 1}).encode(); s.sendall(struct.pack(\">I\", len(b)) + b)\n"
            f'out = open(\"{events_file}\", \"a\")\n'
            "seen = 0\n"
            "while seen < 2:\n"
            "    n = struct.unpack(\">I\", s.recv(4, socket.MSG_WAITALL))[0]\n"
            "    m = s.recv(n, socket.MSG_WAITALL).decode()\n"
            "    if m.startswith(\"{\\\"event\\\":\\\"asks\\\"\"):\n"
            "        out.write(m + \"\\n\"); out.flush(); seen += 1\n"
            "' >/dev/null 2>&1 </dev/null"
        )
        time.sleep(1)
        thread_ask = ev.run(
            "python3 -c '\n"
            "import socket, struct, json, time\n"
            f's = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(\"{ROOT_HELPER_SOCKET}\")\n'
            "def send(obj):\n"
            "    b = json.dumps(obj, separators=(\",\", \":\")).encode()\n"
            "    s.sendall(struct.pack(\">I\", len(b)) + b)\n"
            "def recv():\n"
            "    h = s.recv(4, socket.MSG_WAITALL); n = struct.unpack(\">I\", h)[0]\n"
            "    return json.loads(s.recv(n, socket.MSG_WAITALL).decode())\n"
            "send({\"version\": 2}); assert recv() == {\"version\": 2}\n"
            "send({\"op\": \"ask\", \"id\": \"check-t1\", \"caller\": \"thread\", \"thread\": \"t-check0000001\", "
            "\"act\": {\"title\": \"Run a command as root\", \"rows\": [{\"label\": \"Command\", \"value\": \"/usr/bin/true\", "
            "\"machine\": True}, {\"label\": \"In\", \"value\": \"/\", \"machine\": True}]}})\n"
            "time.sleep(1.5)\n"
            "send({\"op\": \"cancel\", \"id\": \"check-t1\"})\n"
            "print(json.dumps(recv()))\n"
            "'",
            check=False,
        )
        time.sleep(1)
        asks_events = ev.run(f"cat {events_file}", check=False)
        compositor_log = ev.compositor_log()
        ev.check("a thread's ask waits with no Agent's surface: the shell is told, for the mark, and nothing is drawn",
                 '"reply": "ok"' in thread_ask
                 and '{"event":"asks","threads":["t-check0000001"]}' in asks_events
                 and "a thread's ask waits id=check-t1" in compositor_log
                 and compositor_log.count("agent surface shown") == surfaces_before,
                 (thread_ask + asks_events).strip())
        ev.check("a cancelled thread's ask leaves the mark",
                 '{"event":"asks","threads":[]}' in asks_events, asks_events.strip())
        def shell_control(request):
            command = guest.ask_framed(CONTROL_SOCKET, request, strict=True)
            return ev.run(f"chpst -u {SHELL}:{SHELL} {command}", check=False).strip()
        asks_before = ev.compositor_log().count("asks for the person's yes")
        yolo_ask = shell_control({"op": "ask_yolo_mode", "duration": "1-hour"})
        allowance_ask = shell_control({"op": "ask_root_allowance", "thread": "t-check0000001"})
        ev.check("the shell raises no ask for YOLO mode without the person's press on the shell, "
                 "or for a root allowance without their press on the Agent's surface",
                 "requires a recent real press on the shell" in yolo_ask and "error" in allowance_ask
                 and ev.compositor_log().count("asks for the person's yes") == asks_before,
                 f"{yolo_ask} {allowance_ask}")
        yolo_off = shell_control({"op": "yolo_mode_off"})
        allowance_off = shell_control({"op": "end_root_allowance", "thread": "t-check0000001"})
        ev.check("YOLO mode and a thread's root allowance turn off with one act and no ask",
                 yolo_off == '{"reply":"ok"}' and allowance_off == '{"reply":"ok"}',
                 f"{yolo_off} {allowance_off}")

        ev.log()
        ev.log("== what the shell is offered, and its control channel (wayland-info inside the guest)")
        shell = interfaces(ev.run(f"{AS_SHELL} wayland-info | grep -E \"^interface|name:\""))
        exactly(ev, "the shell", shell, APP_ROW | SHELL_ALONE)
        _policy_list("IDLE_ART_OFFERED", IDLE_ART_ROW)
        shell_forbidden = shell_refused()
        ev.check("none of the shell's refused globals is offered to it", not set(shell_forbidden) & shell,
                 ", ".join(sorted(set(shell_forbidden) & shell)))
        shell_guessed = ev.run(f"{AS_SHELL} crowbar-probe guess " + " ".join(shell_forbidden) + " 2>&1; echo exit $?",
                               check=False)
        ev.check(f"each of the {len(shell_forbidden)} shell-refused globals is refused at every global number it could guess",
                 "exit 0" in shell_guessed and "BOUND" not in shell_guessed
                 and shell_guessed.count(": refused at every number it could guess") == len(shell_forbidden))
        ev.check("the shell can create a layer surface",
                 "layer surface created" in ev.run(f"{AS_SHELL} crowbar-probe layer 2>&1 || true"))
        snapshot = ev.run(f"chpst -u {SHELL}:{SHELL} {ASK_CONTROL} 2>&1", check=False)
        ev.check("the shell's user ID is served on the control channel", '"reply":"snapshot"' in snapshot)

        ev.log()
        ev.log("== what an app at the apps' socket is offered, as the person's account")
        client = interfaces(ev.run(f"{AS_CLIENT} wayland-info | grep ^interface"))
        exactly(ev, "an app", client, APP_ROW)
        ev.check("an app is offered all the shell is offered but layer shell", shell - SHELL_ALONE == client,
                 ", ".join(sorted((shell - SHELL_ALONE) ^ client)))

        ev.log()
        ev.log("== an app asks for layer shell, session lock, security contexts, thread capture, and agent manager, which it is refused")
        forbidden = apps_refused()
        ev.check("none of them is offered to it", not set(forbidden) & client,
                 ", ".join(sorted(set(forbidden) & client)))
        guessed = ev.run(f"{AS_CLIENT} crowbar-probe guess " + " ".join(forbidden) + " 2>&1; echo exit $?", check=False)
        ev.check(f"each of the {len(forbidden)} is refused at every global number it could guess",
                 "exit 0" in guessed and "BOUND" not in guessed
                 and guessed.count(": refused at every number it could guess") == len(forbidden))
        layer = ev.run(f"{AS_CLIENT} crowbar-probe layer 2>&1 || true")
        ev.check("an app cannot create a layer surface", "not offered" in layer)

        ev.log()
        ev.log("== keys from the virtual keyboard, through the kernel and libinput")
        ev.run(f"({AS_CLIENT} crowbar-probe keylog first >/tmp/keylog-1.out 2>&1 &); true")
        wait_for(ev, "the first window", lambda: "window mapped" in vm.ssh(
            "cat /tmp/keylog-1.out 2>/dev/null", check=False).stdout)
        check_screencopy(ev)
        qmp.screendump(vm.work / f"compositor-{ev.stamp}-1-first-output.png", 0)
        qmp.key("a", True)
        qmp.key("a", False)
        time.sleep(1)
        keylog = ev.run("cat /tmp/keylog-1.out")
        ev.check("a new window takes the keyboard, and a plain key reaches it",
                 "enter held" in keylog and "key 30 pressed" in keylog and "key 30 released" in keylog)
        # The window opens at 48,48 and is 480 by 320. The output is 1280 by 960.
        qmp.pointer(200 / 1280, 200 / 960)
        qmp.click()
        qmp.key("b", True)
        qmp.key("b", False)
        time.sleep(1)
        keylog = ev.run("cat /tmp/keylog-1.out")
        ev.check("a click on the window keeps the keyboard there, and a plain key reaches it",
                 "key 48 pressed" in keylog and "key 48 released" in keylog)

        ev.log()
        ev.log("== to the console and back, while a second keyboard is unplugged")
        ev.run("rm -f /tmp/unplug; cat >/tmp/second-keyboard.py <<'EOF'\n"
               "import fcntl, os, struct, time\n"
               "fd = os.open('/dev/uinput', os.O_WRONLY)\n"
               "fcntl.ioctl(fd, 0x40045564, 1)  # UI_SET_EVBIT EV_KEY\n"
               "fcntl.ioctl(fd, 0x40045565, 30)  # UI_SET_KEYBIT KEY_A\n"
               "fcntl.ioctl(fd, 0x405c5503, struct.pack('HHHH80sI', 3, 1, 1, 1, b'crowbar-second-keyboard', 0))\n"
               "fcntl.ioctl(fd, 0x5501)  # UI_DEV_CREATE\n"
               "while not os.path.exists('/tmp/unplug'):\n"
               "    time.sleep(0.1)\n"
               "fcntl.ioctl(fd, 0x5502)  # UI_DEV_DESTROY\n"
               "EOF\n"
               "(python3 /tmp/second-keyboard.py >/tmp/second-keyboard.out 2>&1 &); true")
        ev.check("the compositor takes the second keyboard",
                 wait_for(ev, "the second keyboard",
                          lambda: "input device added name=crowbar-second-keyboard" in ev.compositor_log()))
        ev.run("chvt 1")
        ev.check("the session pauses for the console",
                 wait_for(ev, "the pause", lambda: "the session is paused" in ev.compositor_log()))
        ev.run("touch /tmp/unplug; for i in $(seq 50); do "
               "grep -q crowbar-second-keyboard /proc/bus/input/devices || break; sleep 0.1; done")
        ev.check("the second keyboard is unplugged while the console shows",
                 "crowbar-second-keyboard" not in ev.run("cat /proc/bus/input/devices"))
        ev.run("chvt 2")
        ev.check("the session comes back to the desktop",
                 wait_for(ev, "the return", lambda: "the session is back" in ev.compositor_log()))
        time.sleep(1)
        qmp.key("c", True)
        qmp.key("c", False)
        time.sleep(1)
        keylog = ev.run("cat /tmp/keylog-1.out")
        ev.check("back on the desktop, the keyboard that stayed still types into the window",
                 "key 46 pressed" in keylog and "key 46 released" in keylog)

        ev.log()
        ev.log("== a still desktop draws no frames")

        def drawing():
            text = vm.ssh(f"grep -c 'frame drawn' /tmp/compositor.log; grep ctxt_switches /proc/{pid}/status",
                          check=False).stdout
            frames = int(text.split()[0])
            switches = re.findall(r"ctxt_switches:\s+(\d+)", text)
            if len(switches) != 2:
                raise RuntimeError(f"could not read how often the compositor ran: {text!r}")
            return frames, sum(int(number) for number in switches)

        time.sleep(3)
        before = drawing()
        time.sleep(10)
        after = drawing()
        ev.log(f"    frames drawn: {before[0]} then {after[0]}; "
               f"times the compositor's process ran: {before[1]} then {after[1]}")
        ev.check("ten seconds with a window on screen and nothing changing draw no frame", after[0] == before[0])
        # A compositor that redraws on a timer runs about 600 times in ten seconds.
        ev.check("the compositor's process barely ran in those ten seconds", after[1] - before[1] <= 20,
                 f"it ran {after[1] - before[1]} times, of {after[1]} since it started")
        for step in range(10):
            qmp.pointer((300 + 20 * step) / 1280, 300 / 960)
        time.sleep(1)
        moved = drawing()
        ev.log(f"    frames drawn after the pointer moved: {moved[0]}")
        ev.check("moving the pointer, which the compositor draws, draws frames again", moved[0] > after[0])
        time.sleep(3)
        settled = drawing()
        time.sleep(5)
        ev.check("and the desktop is still again afterwards", drawing()[0] == settled[0])

        ev.log()
        ev.log("== plug a second monitor in")
        vm.plug_monitor(1, 1024, 768)
        plugged = wait_for(ev, "the second output",
                           lambda: "output connected name=Virtual-2" in ev.compositor_log())
        ev.check("the hotplug reaches the compositor through udev",
                 "udev says the DRM device changed" in ev.compositor_log())
        ev.check("the second output comes up", plugged)
        outputs = ev.run(f"{AS_CLIENT} wayland-info | grep -A12 \"interface: 'wl_output'\" | grep -E \"name:|width:\"")
        ev.check("a client is told of both outputs",
                 re.search(r"name: Virtual-1", outputs) and re.search(r"name: Virtual-2", outputs))
        time.sleep(1)
        qmp.screendump(vm.work / f"compositor-{ev.stamp}-2-first-output.png", 0)
        qmp.screendump(vm.work / f"compositor-{ev.stamp}-3-second-output.png", 1)
        ev.log(f"screens: {vm.work}/compositor-{ev.stamp}-*.png")

        ev.log()
        ev.log("== Void's own foot, as an app at the apps' socket")
        ev.run(f"({AS_CLIENT} foot --working-directory=/home/{PERSON} sh -c 'echo foot on the CrowbarOS compositor; sleep 60' "
               ">/tmp/foot.out 2>&1 &); true")
        wait_for(ev, "foot", lambda: "app_id=foot" in ev.compositor_log())
        ev.run("cat /tmp/foot.out 2>/dev/null || true", check=False)
        footing = ev.run("pgrep -x foot || echo 'foot is not running'", check=False)
        ev.check("foot opens a window and keeps running",
                 "foot is not running" not in footing and "app_id=foot" in ev.compositor_log())
        foot_uid = ev.run("ps -o uid= -C foot || true", check=False)
        ev.check("foot runs as the person's account", str(PERSON_UID) in foot_uid.split())
        qmp.screendump(vm.work / f"compositor-{ev.stamp}-4-foot.png", 0)
        ev.run("pkill -x foot; true")

        check_lever_settings_centred(ev, qmp)
        check_apps_start(ev)
        check_window_actions(ev, qmp)
        run_agent_input_checks(ev, qmp)
        run_tree_checks(ev, qmp)
    finally:
        qmp.close()


def check_lever_settings_centred(ev, qmp):
    """Lever Settings opens centred on the display the pointer is on."""
    ev.log()
    ev.log("== Lever Settings opens centred on the display the pointer is on")
    app_id = "com.crowbaros.LeverSettings"
    pattern = re.compile(rf"window mapped client=\S+ app_id={re.escape(app_id)} at=(-?\d+),(-?\d+)")

    def mapped_coords():
        return [(int(m.group(1)), int(m.group(2))) for m in pattern.finditer(ev.compositor_log())]

    def open_and_measure(label, pointer_x, pointer_y, expected_x, expected_y):
        before = len(mapped_coords())
        # Tablet spans Virtual-1 (1280x960 at 0,0) + Virtual-2 (1024x768 at 1280,0).
        qmp.pointer(pointer_x / (1280 + 1024), pointer_y / 960)
        time.sleep(0.2)
        ev.run(
            f"rm -f /tmp/lever-centred.out; "
            f"({AS_CLIENT} crowbar-probe keylog 'Lever Settings' --app-id {app_id} >/tmp/lever-centred.out 2>&1 &); true"
        )
        try:
            wait_for(ev, f"Lever Settings window on {label}", lambda: len(mapped_coords()) > before)
            coords = mapped_coords()
            actual = coords[-1] if len(coords) > before else None
            ev.check(
                f"Lever Settings opens centred on {label} when the pointer is there",
                actual == (expected_x, expected_y),
                f"expected ({expected_x}, {expected_y}), got {actual}",
            )
        finally:
            ev.run("pkill -f '[c]rowbar-probe keylog Lever Settings'; true", check=False)

    # crowbar-probe keylog opens a 480x320 toplevel.
    try:
        open_and_measure("Virtual-1", 400, 300, (1280 - 480) // 2, (960 - 320) // 2)
        open_and_measure("Virtual-2", 1280 + 500, 300, 1280 + (1024 - 480) // 2, (768 - 320) // 2)
    finally:
        # Leave the pointer back on Virtual-1 for subsequent checks.
        qmp.pointer(400 / (1280 + 1024), 300 / 960)
        time.sleep(0.2)


TREE_DRIVER = "/usr/local/bin/crowbar-tree-driver"
TREE_DRIVER_SOCK = "/tmp/tree-driver.sock"
AS_LAUNCHED_APP = f"chpst -u {PERSON}:{PERSON} /usr/local/bin/crowbar-launcher as-app"
TREE_THREAD = "t-tree"


def tablet_point(context, rect, node_rect):
    """Where on QEMU's tablet a control's center is: the window's place on
    the desktop, the control's place in the window, over every display."""
    displays = context.get("displays") or [{"x": 0, "y": 0, "width": 1280, "height": 960}]
    left = min(d["x"] for d in displays)
    top = min(d["y"] for d in displays)
    span_w = max(d["x"] + d["width"] for d in displays) - left
    span_h = max(d["y"] + d["height"] for d in displays) - top
    x = rect["x"] + node_rect[0] + node_rect[2] // 2
    y = rect["y"] + node_rect[1] + node_rect[3] // 2
    return (x - left) / span_w, (y - top) / span_h


def calculator_key(reply, rect, expression):
    if not reply.get("ok") or not rect:
        return None
    nodes = {(node["role"], node["name"]): node for node in reply["nodes"]}
    mode = nodes.get(("button", "Standard"))
    entry = nodes.get(("text_input", "Expression"))
    key = nodes.get(("button", "7"))
    result = nodes.get(("status", f"Result {expression or '0'}"))
    copy = nodes.get(("button", "Copy result"))
    for node in (mode, entry, key, result, copy):
        if not node:
            return None
        x, y, width, height = node["rect"]
        if not (0 <= x < x + width <= rect["width"] and 0 <= y < y + height <= rect["height"]):
            return None
    if ("selected" in mode["states"] and "editable" in entry["states"] and entry["value"] == expression
            and "disabled" not in key["states"] and ("disabled" in copy["states"]) == (not expression)):
        return key
    return None


def check_calculator_frames(ev, tree, window):
    ev.log()
    ev.log("== Calculator gives Fulcrum the tree for the frame it draws (#544)")
    target = f"{TREE_THREAD} {window['id']}"
    rect = window.get("rect") or {}
    for key, label, scientific in (
        (None, "the Standard page", False),
        ("Alt+2", "the first read after Alt+2 draws the Scientific page", True),
        ("Alt+1", "the first read after Alt+1 draws the Standard page", False),
    ):
        request = f"key-read {target} {key}" if key else f"read {target}"
        reply = tree(request)
        nodes = reply.get("nodes") or []
        roots = [n["role"] for n in nodes if n["depth"] == 0]
        buttons = [n for n in nodes if n["role"] == "button"]
        modes = [n for n in buttons if n["name"] == "Scientific"]
        sine = [n for n in buttons if n["name"] == "sin("]
        x, y, width, height = modes[0]["rect"] if modes else (0, 0, 0, 0)
        commands = reply.get("commands") or []
        ev.check(f"{label} gives one app tree, with acts and commands and no bus watch",
                 reply.get("ok") is True and reply.get("watched") is False
                 and (key is None or reply.get("drawn") is True)
                 and roots == ["window"] and len(modes) == 1 and "click" in modes[0]["actions"]
                 and 0 <= x < x + width <= rect.get("width", 0) and 0 <= y < y + height <= rect.get("height", 0)
                 and {"calc::Standard", "calc::Scientific"}.issubset(commands) and len(sine) == int(scientific),
                 json.dumps({"request": request, "error": reply.get("error"), "drawn": reply.get("drawn"),
                             "watched": reply.get("watched"), "roots": roots, "commands": commands,
                             "Scientific": modes, "sin(": sine}))


def check_calculator_acts(ev, tree, window, qmp=None):
    target = f"{TREE_THREAD} {window['id']}"
    label = "shared Calculator" if qmp else "the thread's Calculator"

    def capture(number, name):
        if qmp:
            time.sleep(1.8 if number == 11 else 0.3)
            qmp.screendump(ev.vm.work / f"compositor-{ev.stamp}-{number}-calculator-{name}.png", 0)

    def button(reply, name):
        return next((node for node in reply.get("nodes", []) if node["role"] == "button" and node["name"] == name), None)

    def read_page(scientific, expression):
        reply = tree(f"read {target}")
        mode = button(reply, "Scientific" if scientific else "Standard")
        field = next((n for n in reply.get("nodes", []) if n["role"] == "text_input" and n["name"] == "Expression"), None)
        if (reply.get("ok") and reply.get("revision") and not reply.get("watched")
                and mode and "selected" in mode["states"] and bool(button(reply, "sin(")) == scientific
                and field and field["value"] == expression):
            return reply
        return None

    start = wait_for(ev, f"the initial frame in {label}", lambda: read_page(False, ""), timeout=12)
    commands = (start or {}).get("commands", [])
    ev.check(f"{label} offers the Scientific command", "calc::Scientific" in commands, json.dumps(commands))
    if not start or "calc::Scientific" not in commands:
        return
    capture(11, "standard")
    command = f"act {target} {start['revision']} calc::Scientific"
    result = tree(command)
    scientific = wait_for(ev, f"the scientific keys in {label}", lambda: read_page(True, ""), timeout=10) if result.get("ok") else None
    changed = bool(scientific) and scientific["revision"] != start["revision"]
    ev.check(f"the named command shows the scientific keys in {label}", changed, json.dumps(result))
    if not changed:
        return
    capture(12, "scientific")
    stale = tree(command)
    refused = stale.get("reason") == "invalid_request"
    ev.check(f"{label} refuses the earlier revision", refused, json.dumps(stale))
    if not refused:
        return
    key = button(scientific, "7")
    offered = bool(key) and "click" in key["actions"] and "disabled" not in key["states"]
    ev.check(f"{label} offers a click on 7", offered, json.dumps(key))
    if not offered:
        return
    click = tree(f"act {target} {scientific['revision']} {key['id']} click")
    seven = wait_for(ev, f"the expression in {label}", lambda: read_page(True, "7"), timeout=10) if click.get("ok") else None
    result = next((n for n in (seven or {}).get("nodes", []) if n["role"] == "status" and n["name"] == "Result 7"), None)
    ev.check(f"using the offered control shows 7 in the expression and result in {label}",
             bool(result) and seven["revision"] != scientific["revision"], json.dumps([click, result]))
    capture(13, "seven")
    if qmp:
        tree(f"key-read {target} Escape")
        tree(f"key-read {target} Alt+1")


def click_tree_button(tree, window, reply, button):
    if (not reply.get("ok") or not reply.get("revision") or not button
            or "click" not in button["actions"] or "disabled" in button["states"]):
        return {"ok": False, "error": "No click offered", "button": button}
    return tree(f"act {TREE_THREAD} {window} {reply['revision']} {button['id']} click")


def run_tree_checks(ev, qmp):
    """Read the trees of real GTK 4, Qt 6, and Chromium windows through
    Lever's bridge from the accessibility bus Base starts, on a thread's
    socket: under a share and not without one, matched to the right window
    of a process with several, with places a click lands at, each change
    after one, and never while the desktop is locked (#530)."""
    vm = ev.vm

    def ask_shell_control(payload):
        out = ev.run(f"chpst -u {SHELL}:{SHELL} {guest.ask_fulcrum(CONTROL_SOCKET, payload, timeout=10)}")
        return json.loads(out.strip())

    def tree(command):
        code = (
            "import socket, sys\n"
            "s = socket.socket(socket.AF_UNIX)\n"
            "s.settimeout(20)\n"
            f"s.connect('{TREE_DRIVER_SOCK}')\n"
            "s.sendall((sys.argv[1] + '\\n').encode())\n"
            "print(s.makefile('rb').readline().decode().strip())\n"
        )
        out = vm.ssh(f"python3 -c {shlex.quote(code)} {shlex.quote(command)}", check=False, timeout=60).stdout
        try:
            return json.loads(out.strip())
        except ValueError:
            return {"ok": False, "error": out}

    def nodes_of(reply):
        return reply.get("nodes") or []

    def find(reply, role, name):
        return next((n for n in nodes_of(reply) if n["role"] == role and n["name"] == name), None)

    def brief(reply):
        if not reply.get("ok"):
            return json.dumps(reply)
        return "; ".join(f"{'  ' * n['depth']}{n['role']} {n['name']!r} {n['value']!r} {n['states']} "
                         f"{n['actions']} {n['rect']}" for n in nodes_of(reply)[:40])

    def context():
        return (tree("context").get("context") or {})

    def window_id(ctx, title, size=None):
        for w in ctx.get("windows", []):
            if w.get("title") == title and (size is None or (w.get("rect") or {}).get("width") == size[0]):
                return w["id"]
        return None

    ev.log()
    ev.log("== the tree of a shared window's controls, read from the accessibility bus (#530)")
    try:
        ev.run("sv up crowbar-launcher")
        bus_up = wait_for(ev, "the accessibility bus", lambda: vm.ssh(
            f"test -S /run/user/{PERSON_UID}/at-spi/bus && pgrep -f 'at-spi-bus-launcher --launch-immediately'",
            check=False).stdout.strip())
        ev.check("Base's launcher keeps the person's accessibility bus running beside the session bus", bool(bus_up))
        a11y_pid = (bus_up or "").split()[0] if bus_up else ""
        env = ev.run(f"tr '\\0' '\\n' < /proc/{a11y_pid}/environ | grep -E 'ACCESSIBILITY|DBUS_SESSION'",
                     check=False) if a11y_pid else ""
        ev.check("the apps' environment tells Qt and Chromium to offer a tree",
                 "QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1" in env and "ACCESSIBILITY_ENABLED=1" in env, env)

        vm.ssh("cat > /tmp/tree_apps.py", input=(guest.ROOT / "lab/void/tree_apps.py").read_text())
        ev.run("rm -rf /tmp/tree-chromium /tmp/tree-*.out")
        for name, command in (
            ("calc", "/usr/local/bin/crowbaros-calc"),
            ("gtk", "python3 /tmp/tree_apps.py gtk"),
            ("qt", "env QT_QPA_PLATFORM=wayland python3 /tmp/tree_apps.py qt"),
            ("chromium", "chromium --ozone-platform=wayland --user-data-dir=/tmp/tree-chromium --no-first-run "
                         "--no-default-browser-check --password-store=basic "
                         "'data:text/html,<title>Tree Page</title><button>Page button</button>'"),
        ):
            ev.run(f"cd /tmp && setsid -f {AS_LAUNCHED_APP} {command} </dev/null >/tmp/tree-{name}.out 2>&1; true")
        ev.run(f"({AS_CLIENT} crowbar-probe inputlog tree-probe >/tmp/tree-probe.out 2>&1 &); true")
        ev.run(f"rm -f {TREE_DRIVER_SOCK}; cd /tmp && setsid -f {AS_LAUNCHED_APP} {TREE_DRIVER} "
               f"{AGENT_WAYLAND_SOCKET} {TREE_DRIVER_SOCK} </dev/null >/tmp/tree-driver.out 2>&1; true")
        driver_up = wait_for(ev, "Lever's tree driver",
                             lambda: "tree driver ready" in vm.ssh("cat /tmp/tree-driver.out", check=False).stdout)
        ev.check("Lever's bridge binds the tree bridge on Lever's own connection", bool(driver_up),
                 vm.ssh("cat /tmp/tree-driver.out", check=False).stdout)
        if not driver_up:
            return

        def apps_shown():
            ctx = context()
            titles = [w.get("title") for w in ctx.get("windows", [])]
            expected = {"Tree Other", "Tree Qt", "Tree Page - Chromium", "tree-probe", "Calculator"}
            if titles.count("Tree Notes") == 2 and expected.issubset(titles):
                return ctx
            return None

        shown = wait_for(ev, "the apps' windows", apps_shown, timeout=90)
        ctx = shown or context()
        ev.log("windows: " + json.dumps([(w["id"], w["app_id"], w["title"], w.get("rect")) for w in ctx.get("windows", [])]))
        calculator = next((w for w in ctx.get("windows", []) if w.get("title") == "Calculator"
                           and w.get("app_id") == "com.crowbaros.Calc"), None)
        ev.check("Calculator and the GTK 4, Qt 6, and Chromium windows open", bool(shown and calculator),
                 vm.ssh("tail -c 2000 /tmp/tree-calc.out", check=False).stdout)
        if not shown or not calculator:
            return
        calc = calculator["id"]
        big, small = window_id(ctx, "Tree Notes", (400, 300)), window_id(ctx, "Tree Notes", (300, 220))
        other, qt, page, probe = (window_id(ctx, t) for t in ("Tree Other", "Tree Qt", "Tree Page - Chromium", "tree-probe"))
        socket_reply = tree(f"socket {TREE_THREAD}")
        ev.check("Lever makes the thread's socket", socket_reply.get("ok"), json.dumps(socket_reply))

        unshared = tree(f"read {TREE_THREAD} {big}")
        ev.check("with no share, a read is refused as not shared",
                 unshared.get("reason") == "not_shared", json.dumps(unshared))

        unshared = tree(f"read {TREE_THREAD} {calc}")
        ev.check("with no share, Calculator's own tree is refused as not shared",
                 unshared.get("reason") == "not_shared", json.dumps(unshared))

        ev.run("pkill -f '[c]rowbar-probe agent-surface' || true")
        ev.run(f"rm -f /tmp/tree-surface.out; ({AS_SHELL} crowbar-probe agent-surface >/tmp/tree-surface.out 2>&1 &); true")
        wait_for(ev, "shell agent surface",
                 lambda: "agent surface mapped" in vm.ssh("cat /tmp/tree-surface.out 2>/dev/null", check=False).stdout)
        granted = []
        for target in (big, small, other, qt, page, probe, calc):
            ask_shell_control({"op": "focus_agent"})
            time.sleep(0.2)
            qmp.key("x", True)
            qmp.key("x", False)
            time.sleep(0.2)
            kind = "use_window" if target in (calc, small, qt) else "window"
            granted.append(ask_shell_control({"op": "grant_share", "thread": TREE_THREAD, "kind": kind,
                                              "target": target, "scope": "allowance"}))
        ev.run("pkill -f '[c]rowbar-probe agent-surface' || true")
        ev.check("the person shares Calculator, the smaller GTK window and Qt for use and the others for viewing",
                 all(g.get("reply") == "ok" for g in granted), json.dumps(granted))

        big_tree = tree(f"read {TREE_THREAD} {big}")
        ev.log(f"GTK 4, big window: {brief(big_tree)}")
        small_tree = tree(f"read {TREE_THREAD} {small}")
        ev.log(f"GTK 4, small window: {brief(small_tree)}")
        other_tree = tree(f"read {TREE_THREAD} {other}")
        save = find(big_tree, "button", "Save big")
        entry = next((n for n in nodes_of(big_tree) if n["role"] == "text_input"), None)
        remember = find(big_tree, "check_box", "Remember")
        ev.check("GTK 4's tree comes from the bus with AccessKit's roles, states, text, and acts",
                 big_tree.get("watched") is True and bool(save) and "click" in save["actions"] and "focusable" in save["states"]
                 and bool(entry) and entry["value"] == "Save big text" and "editable" in entry["states"]
                 and bool(remember) and "checked" in remember["states"], brief(big_tree))
        ev.check("of one process's two windows titled alike, each read gives that window's tree, told apart by size",
                 bool(save) and not find(big_tree, "button", "Save small")
                 and bool(find(small_tree, "button", "Save small")) and not find(small_tree, "button", "Save big")
                 and bool(find(other_tree, "button", "Other")), brief(small_tree))
        big_rect = next((w.get("rect") for w in ctx["windows"] if w["id"] == big), None)
        ev.check("GTK 4's places are in the window's own coordinates, inside the window",
                 bool(save) and bool(big_rect) and 0 <= save["rect"][0] < big_rect["width"]
                 and 0 <= save["rect"][1] < big_rect["height"] and save["rect"][2] > 0, json.dumps([save, big_rect]))
        denied = click_tree_button(tree, big, big_tree, save)
        ev.check("the view share refuses Save big even though its button offers a click",
                 denied.get("reason") == "not_shared", json.dumps(denied))
        save_small = find(small_tree, "button", "Save small")
        clicked = click_tree_button(tree, small, small_tree, save_small)
        saved = wait_for(ev, "the small GTK button's new label", lambda: find(
            tree(f"read {TREE_THREAD} {small}"), "button", "Saved small"), timeout=15) if clicked.get("ok") else None
        untouched = find(tree(f"read {TREE_THREAD} {big}"), "button", "Save big")
        ev.check("clicking Save small through the bridge changes only the smaller of the two GTK windows",
                 bool(saved and untouched), json.dumps([save_small, clicked, saved, untouched]))

        qt_tree = tree(f"read {TREE_THREAD} {qt}")
        ev.log(f"Qt 6: {brief(qt_tree)}")
        qt_button = find(qt_tree, "button", "Qt Press")
        ev.check("Qt 6's tree comes from the bus, with its button's press and its check box checked",
                 bool(qt_button) and "click" in qt_button["actions"]
                 and bool(find(qt_tree, "check_box", "Qt check"))
                 and "checked" in find(qt_tree, "check_box", "Qt check")["states"]
                 and any(n["role"] == "text_input" and n["value"] == "qt text" for n in nodes_of(qt_tree)),
                 brief(qt_tree))

        page_tree = tree(f"read {TREE_THREAD} {page}")
        ev.log(f"the person's Chromium: {brief(page_tree)}")
        ev.check("the person's Chromium, started without the flag, gives its window and no controls",
                 page_tree.get("ok") and len(nodes_of(page_tree)) == 1
                 and nodes_of(page_tree)[0]["role"] == "window", brief(page_tree))
        probe_tree = tree(f"read {TREE_THREAD} {probe}")
        ev.check("a window whose app is not on the bus is refused as having no tree, with the reason",
                 probe_tree.get("reason") == "unavailable" and "not on the accessibility bus" in probe_tree.get("error", ""),
                 json.dumps(probe_tree))

        # Drive the click through QEMU rather than the Agent's pointer to isolate the tree coordinates.
        for wid, node, title, after in ((big, save, "Tree Notes", "Tree Notes saved"),
                                        (qt, qt_button, "Tree Qt", "Tree Qt pressed")):
            ctx = context()
            rect = next((w.get("rect") for w in ctx.get("windows", []) if w["id"] == wid), None)
            pressed = False
            if node and rect:
                ask_shell_control({"op": "focus_window", "id": wid})
                time.sleep(0.5)
                qmp.pointer(*tablet_point(ctx, rect, node["rect"]))
                qmp.click()
                pressed = wait_for(ev, f"{after}", lambda: any(
                    w["id"] == wid and w["title"] == after for w in context().get("windows", [])), timeout=10)
            ev.check(f"a click at the center the tree gives for {node and node['name']!r} presses it ({title})",
                     bool(pressed), json.dumps([node, rect]))

        time.sleep(2.4)
        qt_pressed = tree(f"read {TREE_THREAD} {qt}")
        clicked = click_tree_button(tree, qt, qt_pressed, find(qt_pressed, "button", "Qt Press"))
        restored = wait_for(ev, "Qt's original title", lambda: any(
            w["id"] == qt and w["title"] == "Tree Qt" for w in context().get("windows", [])),
            timeout=10) if clicked.get("ok") else None
        ev.check("clicking Qt Press through the bridge restores the title after the pointer click",
                 bool(restored), json.dumps([clicked, brief(qt_pressed)]))

        changed = wait_for(ev, "the tree's change", lambda: find(tree(f"read {TREE_THREAD} {big}"), "button", "Saved big"),
                           timeout=15)
        ev.check("the bridge gives the change: the pressed button's new name, in the renamed window's tree",
                 bool(changed), brief(tree(f"read {TREE_THREAD} {big}")))

        ask_shell_control({"op": "revoke_share", "thread": TREE_THREAD, "kind": "use_window", "target": small})
        revoked = tree(f"read {TREE_THREAD} {small}")
        ev.check("once its share ends, a window's tree is refused as not shared",
                 revoked.get("reason") == "not_shared", json.dumps(revoked))
        check_calculator_frames(ev, tree, calculator)
        ask_shell_control({"op": "focus_window", "id": calc})
        check_calculator_acts(ev, tree, calculator, qmp)
        ctx = context()
        rect = next((w.get("rect") for w in ctx["windows"] if w["id"] == calc), None)

        def calculator_result(expression):
            reply = {}

            def read():
                nonlocal reply
                reply = tree(f"read {TREE_THREAD} {calc}")
                return calculator_key(reply, rect, expression)

            key = wait_for(ev, f"Calculator result {expression or '0'}", read, timeout=15)
            ev.check(f"the thread reads Calculator's mode, expression, keys and result {expression or '0'}",
                     bool(key), brief(reply))
            return key

        key = calculator_result("")
        if key:
            qmp.pointer(*tablet_point(ctx, rect, key["rect"]))
            qmp.click()
            if calculator_result("7"):
                qmp.key("2", True)
                qmp.key("2", False)
                calculator_result("72")

        lock = ask_shell_control({"op": "lock"})
        locked = tree(f"read {TREE_THREAD} {qt}")
        calc_locked = tree(f"read {TREE_THREAD} {calc}")
        unlock = ask_shell_control({"op": "unlock"})
        ev.check("while the desktop is locked, a read is refused as locked, share or not",
                 lock.get("reply") == "ok" and locked.get("reason") == "locked", json.dumps([lock, locked, unlock]))
        ev.check("the lock also refuses a read of Calculator's own tree",
                 calc_locked.get("reason") == "locked", json.dumps(calc_locked))
        calc_after = tree(f"read {TREE_THREAD} {calc}")
        ev.check("after unlocking, Calculator's own tree is readable without a bus watch",
                 calc_after.get("watched") is False and bool(find(calc_after, "button", "Scientific")), brief(calc_after))
        ask_shell_control({"op": "revoke_share", "thread": TREE_THREAD, "kind": "use_window", "target": calc})
        calc_revoked = tree(f"read {TREE_THREAD} {calc}")
        ev.check("revoking use of Calculator ends access to its tree",
                 calc_revoked.get("reason") == "not_shared", json.dumps(calc_revoked))
        after = tree(f"read {TREE_THREAD} {qt}")
        ev.check("after unlocking, the share's read works again",
                 bool(find(after, "button", "Qt Press")), brief(after))

        if socket_reply.get("path"):
            display = shlex.quote(socket_reply["path"])
            ev.run(f"cd /tmp && setsid -f {AS_LAUNCHED_APP} env WAYLAND_DISPLAY={display} CROWBAR_THREAD_ID={TREE_THREAD} "
                   "/usr/local/bin/crowbaros-calc </dev/null >/tmp/tree-thread-calc.out 2>&1; true")
            owned = wait_for(ev, "the thread's Calculator", lambda: next((
                w for w in context().get("windows", []) if w.get("app_id") == "com.crowbaros.Calc"
                and w.get("thread") == TREE_THREAD and w.get("workspace") == 0), None))
            ev.check("the thread opens its own Calculator on its workspace", bool(owned), json.dumps(owned))
            if owned:
                check_calculator_acts(ev, tree, owned)
        run_thread_chromium_checks(ev, tree, ask_shell_control, nodes_of, find, brief)
    finally:
        tree("quit")
        vm.ssh("pkill -f '[c]rowbar-tree-driver'; pkill -f '[t]ree_apps.py'; pkill -f '[t]ree-chromium'; "
               "pkill -f '[c]rowbaros/threads/'; pkill -f '[c]rowbaros-calc'; "
               "pkill -f '[c]rowbar-probe inputlog tree-probe'; true", check=False)
        ev.log("tree driver: " + vm.ssh("cat /tmp/tree-driver.out", check=False).stdout[-2000:])


THREAD_PROFILES = f"/home/{PERSON}/.local/state/crowbaros/threads"
RENDERER_FLAG = "--force-renderer-accessibility"


def chromium_page(title):
    """A page whose content a tree shows: its title, a heading, and a button."""
    return shlex.quote(f"data:text/html,<title>{title}</title><h1>{title} heading</h1>"
                       f"""<button onclick="this.textContent='Accepted'">{title} button</button>""")


def run_thread_chromium_checks(ev, tree, ask_shell_control, nodes_of, find, brief):
    """A Chromium a thread starts, through Base's wrapper with the thread's
    ID set as Lever sets it, is a process of its own on the thread's socket:
    its window is the thread's, in its Agent's workspace, and the thread
    reads the page in its tree with no share. The person's own Chromium runs
    without the flag before and after, and a start of theirs is never handed
    to the thread's (#545)."""
    vm = ev.vm
    ev.log()
    ev.log("== a Chromium a thread starts has its pages in its tree, and the person's has no flag (#545)")

    def browsers():
        """Each Chromium browser process, not its renderers or helpers, with its command line."""
        out = vm.ssh("for p in $(pgrep -x chromium); do c=$(tr '\\0' ' ' </proc/$p/cmdline); "
                     "case \"$c\" in ''|*--type=*) ;; *) echo \"$p $c\";; esac; done", check=False).stdout
        ev.log("browsers: " + json.dumps(out.splitlines()))
        return [line.split(" ", 1)[1] for line in out.splitlines() if " " in line]

    def window(title):
        return next((w for w in ask_shell_control({"op": "snapshot"}).get("windows", [])
                     if w.get("title") == f"{title} - Chromium"), None)

    def start(env, command, out, wait=False):
        run = f"cd /tmp && {AS_LAUNCHED_APP} env {env} {command}"
        if wait:
            # Bound with timeout so a regression that fails to hand off to the existing browser does not hang.
            return ev.run(f"{run.replace(command, 'timeout -k 5 30 ' + command, 1)} </dev/null 2>&1 | tail -3; true",
                          check=False)
        return ev.run(f"{run.replace(AS_LAUNCHED_APP, 'setsid -f ' + AS_LAUNCHED_APP, 1)} "
                      f"</dev/null >{out} 2>&1; true", check=False)

    persons = [c for c in browsers() if "/tmp/tree-chromium " in c]
    ev.check("before a thread starts one, the person's Chromium runs without the flag",
             len(persons) == 1 and RENDERER_FLAG not in persons[0], json.dumps(persons))

    sock = tree(f"socket {TREE_THREAD}").get("path", "")
    on_thread = f"WAYLAND_DISPLAY={shlex.quote(sock)} CROWBAR_THREAD_ID={TREE_THREAD}"
    profile = f"{THREAD_PROFILES}/{TREE_THREAD}/chromium"

    said = start(on_thread, "/usr/bin/chromium --ozone-platform=wayland --user-data-dir=/tmp/tree-chromium "
                 f"{RENDERER_FLAG} {chromium_page('Handed Over')}", "/tmp/handed-over.out", wait=True)
    handed = wait_for(ev, "the handed-over page", lambda: window("Handed Over"), timeout=20)
    ev.check("with the person's profile, a thread's start is handed to the person's Chromium: "
             "the person's window, on their workspace, and no flag",
             "Opening in existing browser session" in said and bool(handed) and not handed.get("thread")
             and handed.get("workspace") != 0
             and all(RENDERER_FLAG not in c for c in browsers() if "/tmp/tree-chromium " in c),
             json.dumps([said, handed]))

    start(on_thread, f"chromium --password-store=basic {chromium_page('Agent Page')}", "/tmp/thread-chromium.out")
    agent = wait_for(ev, "the thread's Chromium", lambda: window("Agent Page"), timeout=60)
    ev.check("a Chromium the thread starts is the thread's window, in its Agent's workspace",
             bool(agent) and agent.get("thread") == TREE_THREAD and agent.get("workspace") == 0, json.dumps(agent))
    theirs = [c for c in browsers() if f"--user-data-dir={profile} " in c]
    ev.check("Base's wrapper starts it as a process of its own, with the thread's profile and the flag",
             len(theirs) == 1 and RENDERER_FLAG in theirs[0], json.dumps(theirs))
    kept = ev.run(f"stat -c '%U %a' {profile} {THREAD_PROFILES}", check=False).split("\n")
    ev.check("the thread's profile is the person's alone",
             kept[:2] == [f"{PERSON} 700", f"{PERSON} 700"], json.dumps(kept))
    if agent:
        last_revision = None

        def page_read():
            nonlocal last_revision
            reply = tree(f"read {TREE_THREAD} {agent['id']}")
            previous, last_revision = last_revision, reply.get("revision")
            if last_revision and previous == last_revision and find(reply, "button", "Agent Page button"):
                return reply
            return None
        page = wait_for(ev, "the page in the thread's tree", page_read, timeout=40)
        reply = page or tree(f"read {TREE_THREAD} {agent['id']}")
        ev.log(f"the thread's Chromium: {brief(reply)}")
        button = find(reply, "button", "Agent Page button")
        ev.check("the thread reads the page's document, heading, and button in its Chromium's tree, with no share",
                 bool(page) and bool(find(reply, "document", "Agent Page"))
                 and any(n["role"] == "heading" and n["name"] == "Agent Page heading" for n in nodes_of(reply))
                 and button["rect"][2] > 0 and button["rect"][3] > 0, brief(reply))

        ev.check("the page button offers a click", bool(button) and "click" in button["actions"]
                 and bool(reply.get("revision")), json.dumps(button))
        if button and "click" in button["actions"] and reply.get("revision"):
            target = f"{TREE_THREAD} {agent['id']}"
            clicked = click_tree_button(tree, agent["id"], reply, button)
            changed = wait_for(ev, "the new page button label", lambda: find(
                tree(f"read {target}"), "button", "Accepted"), timeout=15) if clicked.get("ok") else None
            ev.check("the offered page button in the thread's Chromium changes its label after a click",
                     bool(changed), json.dumps([clicked, changed]))

    said = start(on_thread, f"chromium --password-store=basic {chromium_page('Agent Again')}",
                 "/tmp/thread-again.out", wait=True)
    again = wait_for(ev, "the thread's second page", lambda: window("Agent Again"), timeout=20)
    ev.check("the thread's second start goes to its own Chromium, and its window is the thread's",
             bool(again) and again.get("thread") == TREE_THREAD
             and len([c for c in browsers() if f"--user-data-dir={profile} " in c]) == 1,
             json.dumps([said, again]))

    start("", f"chromium --user-data-dir=/tmp/tree-chromium --password-store=basic {chromium_page('Person Again')}",
          "/tmp/person-again.out", wait=True)
    start("", f"chromium --user-data-dir=/tmp/tree-chromium-after --password-store=basic {chromium_page('Person After')}",
          "/tmp/person-after.out")
    person_again = wait_for(ev, "the person's next page", lambda: window("Person Again"), timeout=20)
    person_after = wait_for(ev, "the person's new Chromium", lambda: window("Person After"), timeout=60)
    after = browsers()
    persons = [c for c in after if f"{THREAD_PROFILES}/" not in c]
    ev.check("after a thread has started one, the person's Chromium, running and started anew, has no flag "
             "and its windows are the person's",
             bool(person_again) and not person_again.get("thread")
             and bool(person_after) and not person_after.get("thread")
             and any("/tmp/tree-chromium-after " in c for c in persons)
             and len(persons) == 2 and all(RENDERER_FLAG not in c for c in persons),
             json.dumps([person_again, person_after, after]))


def check_apps_start(ev):
    """Verify `crowbar apps list` and the person's own `crowbar apps start`
    launch a real app through Base's launcher service, as the person's app.
    A thread's start is checked with the Agent's workspace
    (`run_thread_apps_start_checks`)."""
    vm = ev.vm
    ev.log()
    ev.log("== starting the person's app through Base's launcher with crowbar apps start (#612)")
    person_sock = f"/run/user/{PERSON_UID}/crowbar-launcher/socket"
    try:
        ev.run("sv up crowbar-launcher")
        launcher_up = wait_for(
            ev,
            "Base's launcher person socket",
            lambda: vm.ssh(f"test -S {person_sock} && echo ready", check=False).stdout.strip() == "ready",
        )
        ev.check("Base's launcher service binds the person's launch socket", bool(launcher_up))
        if not launcher_up:
            return

        listed_raw = ev.run(
            f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
            "/usr/local/bin/crowbar apps list --json",
            check=False,
        )
        try:
            listed = json.loads(listed_raw)
        except ValueError:
            listed = {}
        app_ids = {a.get("id") for a in listed.get("apps", []) if isinstance(a, dict)}
        ev.check("crowbar apps list includes foot.desktop", "foot.desktop" in app_ids, f"count={len(app_ids)}")

        before_foot = ev.compositor_log().count("app_id=foot")
        start_out = ev.run(
            f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
            "/usr/local/bin/crowbar apps start foot.desktop --json",
            check=False,
        )
        try:
            started = json.loads(start_out)
        except ValueError:
            started = {}
        ev.check(
            "the person's crowbar apps start starts the person's app",
            started.get("id") == "foot.desktop" and started.get("started") is True
            and started.get("for") == "person",
            f"reply={started!r}",
        )

        opened = wait_for(
            ev,
            "foot started by crowbar apps start",
            lambda: (
                ev.compositor_log().count("app_id=foot") > before_foot
                and bool(vm.ssh("pgrep -x foot", check=False).stdout.strip())
            ),
        )
        ev.check("crowbar apps start opens foot on Fulcrum", bool(opened))
        foot_pid = ev.run("pgrep -x foot | head -n 1", check=False).strip()
        if foot_pid.isdigit():
            foot_uid = ev.run(f"awk '/^Uid:/ {{print $2}}' /proc/{foot_pid}/status", check=False).strip()
            foot_env = ev.run(f"tr '\\0' '\\n' < /proc/{foot_pid}/environ", check=False)
            ev.check(
                "foot started by crowbar apps start runs as the person on the person's socket",
                foot_uid == str(PERSON_UID)
                and "WAYLAND_DISPLAY=wayland-0" in foot_env.splitlines()
                and not any(line.startswith("CROWBAR_THREAD_ID=") for line in foot_env.splitlines()),
                f"pid={foot_pid} uid={foot_uid}",
            )
        else:
            ev.check("foot started by crowbar apps start runs as the person on the person's socket", False, "no foot pid")

        uri_desktop = f"/home/{PERSON}/.local/share/applications/crowbar-uri-check.desktop"
        uri_script = "/tmp/crowbar-uri-check.sh"
        uri_out = "/tmp/crowbar-uri-check.out"
        ev.run(
            f"rm -f {uri_script} {uri_out} {uri_out}.tmp && "
            f"printf '#!/bin/sh\\nprintf \"%%s\\n\" \"${{1:-unset}}\" > {uri_out}.tmp && mv {uri_out}.tmp {uri_out}\\n' > {uri_script} && "
            f"chmod 0755 {uri_script} && "
            f"chpst -u {PERSON}:{PERSON} sh -c 'mkdir -p \"$(dirname \"$1\")\" && "
            f"printf \"[Desktop Entry]\\nType=Application\\nName=URI Check\\nExec=/bin/sh {uri_script} %%u\\n\" > \"$1\"' _ {uri_desktop}"
        )
        uri_rc = ev.run(
            f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
            "/usr/local/bin/crowbar apps start crowbar-uri-check.desktop https://example.org/crowbar-check --json >/dev/null 2>&1; echo $?",
            check=False,
        ).strip()
        uri_got = ""
        if uri_rc == "0":
            if wait_for(ev, "URI check output", lambda: vm.ssh(f"test -f {uri_out} && echo ok", check=False).stdout.strip() == "ok"):
                uri_got = ev.run(f"cat {uri_out}", check=False).strip()
        foot_link_rc = ev.run(
            f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
            "/usr/local/bin/crowbar apps start foot.desktop https://example.org/crowbar-check --json >/dev/null 2>&1; echo $?",
            check=False,
        ).strip()
        ev.check(
            "crowbar apps start delivers an HTTPS link unchanged to a %u entry and refuses it on foot.desktop",
            uri_rc == "0" and uri_got == "https://example.org/crowbar-check" and foot_link_rc == "2",
            f"uri_rc={uri_rc} uri_got={uri_got!r} foot_link_rc={foot_link_rc}",
        )
    finally:
        ev.run("pkill -x foot; true", check=False)
        ev.run(
            f"rm -f /home/{PERSON}/.local/share/applications/crowbar-uri-check.desktop "
            "/tmp/crowbar-uri-check.sh /tmp/crowbar-uri-check.out /tmp/crowbar-uri-check.out.tmp",
            check=False,
        )
        ev.run("sv down crowbar-launcher", check=False)
        wait_for(
            ev,
            "Base's launcher service to stop",
            lambda: not any_running(vm.ssh("sv status crowbar-launcher", check=False).stdout),
            timeout=15,
        )


def check_window_actions(ev, qmp):
    """Drive the actions on windows and workspaces with the real `crowbar`
    command, as the person and as a thread's process on the person's actions
    socket, and hold a key down on the guest's keyboard to show a thread is
    refused while the person types."""
    vm = ev.vm
    ev.log()
    ev.log("== the actions on windows and workspaces with crowbar windows and workspaces")
    as_person = (f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
                 f"CROWBAR_ACTIONS_SOCKET={PERSON_ACTIONS_SOCKET} /usr/local/bin/crowbar")
    thread_cg = "/sys/fs/cgroup/crowbar-lever/threads/t-windows001"

    def crowbar(args, in_thread=False):
        """Runs crowbar as the person, or from inside a thread's control group,
        and returns its exit status and output."""
        command = f"{as_person} {args} --json"
        if in_thread:
            command = f"sh -c 'printf \"%s\\n\" \"$$\" > {thread_cg}/cgroup.procs && exec {command}'"
        out = ev.run(f"{command} >/tmp/wa.out 2>/tmp/wa.err; echo exit=$?; cat /tmp/wa.out; "
                     "echo ==stderr; cat /tmp/wa.err", check=False)
        status = re.match(r"\s*exit=(\d+)", out)
        body = out.split("==stderr", 1)[0][status.end():] if status else ""
        try:
            reply = json.loads(body) if body.strip() else {}
        except ValueError:
            reply = {}
        return (int(status.group(1)) if status else -1), reply, out

    def windows():
        code, reply, _ = crowbar("windows list")
        if code != 0:
            return {}, 0
        return {w.get("title"): w for w in reply.get("windows", [])}, reply.get("workspace", 0)

    try:
        ev.run(f"chpst -u {PERSON}:{PERSON} mkdir -p {thread_cg}")
        for title in ("wa-one", "wa-two"):
            ev.run(f"({AS_CLIENT} crowbar-probe keylog {title} >/tmp/{title}.out 2>&1 &); true")
            wait_for(ev, title, lambda title=title: "window mapped" in vm.ssh(
                f"cat /tmp/{title}.out 2>/dev/null", check=False).stdout)
        listed, shows = windows()
        one, two = listed.get("wa-one", {}), listed.get("wa-two", {})
        ev.check("crowbar windows list gives each window's ID, app, workspace, and display, and which has the keyboard",
                 shows == 1 and one.get("workspace") == 1 and two.get("workspace") == 1
                 and str(one.get("id", "")).startswith("0x") and one.get("display") in ("Virtual-1", "Virtual-2")
                 and two.get("focused") is True and one.get("focused") is False,
                 f"workspace={shows} windows={listed}")
        one_id, two_id = one.get("id", "0x0"), two.get("id", "0x0")

        code, reply, out = crowbar(f"windows move {one_id} 3")
        listed, shows = windows()
        ev.check("crowbar windows move moves a window and leaves the workspace that shows",
                 code == 0 and reply.get("moved") is True
                 and listed.get("wa-one", {}).get("workspace") == 3 and shows == 1, out)
        code, reply, out = crowbar("workspaces show 3")
        ev.check("crowbar workspaces show shows a workspace",
                 code == 0 and reply.get("shown") is True and windows()[1] == 3, out)
        code, reply, out = crowbar(f"windows focus {two_id}")
        listed, shows = windows()
        ev.check("crowbar windows focus shows the window's workspace and gives it the keyboard",
                 code == 0 and shows == 1 and listed.get("wa-two", {}).get("focused") is True, out)

        qmp.key("a", True)
        try:
            t_code, _, t_out = crowbar(f"windows focus {one_id}", in_thread=True)
            m_code, _, m_out = crowbar(f"windows move {one_id} 1", in_thread=True)
        finally:
            qmp.key("a", False)
        heard = ev.run("cat /tmp/wa-two.out", check=False)
        ev.check("the held key went to the window with the keyboard",
                 "key 30 pressed" in heard and "key 30 released" in heard, heard)
        ev.check("while the person types, a thread is refused a focus that would move their keyboard",
                 t_code == 3 and "typing" in t_out, t_out)
        ev.check("while the person types, a thread may move a window that does not have the keyboard",
                 m_code == 0 and windows()[0].get("wa-one", {}).get("workspace") == 1, m_out)
        p_code, _, p_out = crowbar(f"windows focus {one_id}")
        ev.check("the person's own crowbar call moves the keyboard while they type",
                 p_code == 0 and windows()[0].get("wa-one", {}).get("focused") is True, p_out)
        time.sleep(5.5)
        q_code, _, q_out = crowbar(f"windows focus {two_id}", in_thread=True)
        ev.check("five seconds after the person's last key, the thread's focus goes ahead",
                 q_code == 0 and windows()[0].get("wa-two", {}).get("focused") is True, q_out)

        # The probe does not close when asked; Fulcrum logs that it asked.
        asked = ev.compositor_log().count("window close requested")
        code, reply, out = crowbar(f"windows close {one_id}")
        ev.check("crowbar windows close asks the window to close, and says it is still open",
                 code == 0 and reply.get("closed") is False and "dialog" not in reply
                 and ev.compositor_log().count("window close requested") == asked + 1, out)

        bad_code, _, bad_out = crowbar("workspaces show 10")
        ev.check("crowbar refuses a workspace that is not 1 to 9 before it asks Fulcrum", bad_code == 2, bad_out)
        log = ev.compositor_log()
        ev.check("Fulcrum logs who arranged each window, the person or the thread",
                 "windows: the person moves" in log and "acts for thread t-windows001" in log
                 and "refused typing" in log)
    finally:
        ev.run("pkill -f 'crowbar-probe keylog wa-[ot]'; rm -f /tmp/wa-one.out /tmp/wa-two.out /tmp/wa.out /tmp/wa.err; true",
               check=False)
        ev.run(f"rmdir {thread_cg} 2>/dev/null || true", check=False)


def format_driver_cmd(payload):
    if isinstance(payload, str):
        return payload
    op = payload["op"]
    if op == "snapshot":
        return "snapshot"
    if op == "thread_socket":
        return f"thread_socket {payload['thread']}"
    if op == "input_click":
        return f"input_click {payload['thread']} {payload['id']} {payload['x']} {payload['y']} {payload['wait_ms']}"
    if op == "input_key":
        return f"input_key {payload['thread']} {payload['id']} {payload['key']} {payload['wait_ms']}"
    if op == "input_text":
        return f"input_text {payload['thread']} {payload['id']} {payload['wait_ms']} {payload['text']}"
    raise ValueError(f"unsupported driver op: {op}")


def run_agent_input_checks(ev, qmp):
    """Drive the person's input through QEMU while Agent ops drive a shared
    window, checking isolation, focus-without-hold, human step-in hold, and
    Super+Escape global stop with preserved shares."""
    vm = ev.vm

    def ask_shell_control(payload):
        out = ev.run(f"chpst -u {SHELL}:{SHELL} {guest.ask_fulcrum(CONTROL_SOCKET, payload, timeout=10)}")
        return json.loads(out.strip())

    def ask_agent_driver(payload):
        body = format_driver_cmd(payload)
        code = (
            "import socket, sys\n"
            "s = socket.socket(socket.AF_UNIX)\n"
            "s.settimeout(15)\n"
            "s.connect('/tmp/agent-driver.sock')\n"
            "s.sendall((sys.argv[1] + '\\n').encode())\n"
            "print(s.makefile('rb').readline().decode().strip())\n"
        )
        out = ev.run(f"python3 -c {shlex.quote(code)} {shlex.quote(body)}")
        return json.loads(out.strip())

    def start_agent_driver(payload, out_path):
        body = format_driver_cmd(payload)
        code = (
            "import socket, sys\n"
            "s = socket.socket(socket.AF_UNIX)\n"
            "s.settimeout(15)\n"
            "s.connect('/tmp/agent-driver.sock')\n"
            "s.sendall((sys.argv[1] + '\\n').encode())\n"
            "print(s.makefile('rb').readline().decode().strip())\n"
        )
        ev.run(f"rm -f {out_path}; (python3 -c {shlex.quote(code)} {shlex.quote(body)} >{out_path} 2>&1 &); true")

    def finish_agent_driver(out_path, what):
        line = wait_for(ev, what, lambda: vm.ssh(f"cat {out_path} 2>/dev/null", check=False).stdout.strip())
        if not line:
            raise RuntimeError(f"timed out waiting for {what}")
        return json.loads(line)

    ev.log()
    ev.log("== Agent input, human step-in hold, and Super+Escape global stop")
    ev.run("pkill -f '[c]rowbar-probe' || true; rm -f /tmp/agent-shared.out /tmp/agent-person.out "
           "/tmp/agent-surface.out /tmp/agent-driver.out /tmp/agent-driver.sock")
    try:
        ev.run(f"({AS_APP} crowbar-probe agent-driver {AGENT_WAYLAND_SOCKET} /tmp/agent-driver.sock "
               ">/tmp/agent-driver.out 2>&1 &); true")
        driver_up = wait_for(ev, "the persistent Wayland Agent driver",
                             lambda: "driver ready" in vm.ssh("cat /tmp/agent-driver.out 2>/dev/null", check=False).stdout)
        ev.check("the persistent Wayland Agent driver connects", bool(driver_up))

        ev.run(f"({AS_CLIENT} crowbar-probe inputlog agent-shared >/tmp/agent-shared.out 2>&1 &); true")
        wait_for(ev, "shared inputlog window",
                 lambda: "window mapped" in vm.ssh("cat /tmp/agent-shared.out 2>/dev/null", check=False).stdout)
        ev.run(f"({AS_CLIENT} crowbar-probe inputlog person-window >/tmp/agent-person.out 2>&1 &); true")
        wait_for(ev, "person inputlog window",
                 lambda: "window mapped" in vm.ssh("cat /tmp/agent-person.out 2>/dev/null", check=False).stdout)

        snap = ask_shell_control({"op": "snapshot"})
        windows = snap.get("windows", [])
        shared_win = next((c for c in windows if c.get("title") == "agent-shared"), None)
        person_win = next((c for c in windows if c.get("title") == "person-window"), None)
        ev.check("both probe windows appear in Fulcrum's snapshot",
                 shared_win is not None and person_win is not None, json.dumps(windows))
        if shared_win is None or person_win is None:
            return
        shared_addr = shared_win["id"]
        person_addr = person_win["id"]

        # Send a real QEMU key to the shell's agent surface so Fulcrum records human verification before grant_share.
        ev.run(f"({AS_SHELL} crowbar-probe agent-surface >/tmp/agent-surface.out 2>&1 &); true")
        wait_for(ev, "shell agent surface",
                 lambda: "agent surface mapped" in vm.ssh("cat /tmp/agent-surface.out 2>/dev/null", check=False).stdout)
        ask_shell_control({"op": "focus_agent"})
        time.sleep(0.2)
        qmp.key("x", True)
        qmp.key("x", False)
        time.sleep(0.2)
        grant = ask_shell_control({
            "op": "grant_share",
            "thread": "t-check",
            "kind": "use_window",
            "target": shared_addr,
            "scope": "allowance",
        })
        ev.check("shell grants a human-verified use_window allowance on the shared window",
                 grant.get("reply") == "ok", json.dumps(grant))
        ev.run("pkill -f '[c]rowbar-probe agent-surface' || true")
        time.sleep(0.2)

        ask_shell_control({"op": "focus_window", "id": person_addr})
        time.sleep(0.2)
        click_reply = ask_agent_driver({
            "op": "input_click",
            "thread": "t-check",
            "id": shared_addr,
            "x": 100,
            "y": 100,
            "wait_ms": 50,
        })
        start_agent_driver({
            "op": "input_text",
            "thread": "t-check",
            "id": shared_addr,
            "text": "a" * 24,
            "wait_ms": 50,
        }, "/tmp/agent-concurrent.out")
        time.sleep(0.15)
        qmp.key("p", True)
        qmp.key("p", False)
        qmp.key("q", True)
        qmp.key("q", False)
        text_reply = finish_agent_driver("/tmp/agent-concurrent.out", "concurrent Agent input_text")
        time.sleep(0.3)
        shared_log = ev.run("cat /tmp/agent-shared.out")
        person_log = ev.run("cat /tmp/agent-person.out")
        ev.check("Agent click and concurrent paced typing reach only the shared window while person keys reach only the person's window",
                 click_reply.get("reply") == "input_done" and text_reply.get("reply") == "input_done"
                 and "button 272 pressed" in shared_log
                 and shared_log.count("key 30 pressed") == 24
                 and "key 25 pressed" not in shared_log and "key 16 pressed" not in shared_log
                 and "key 25 pressed" in person_log and "key 16 pressed" in person_log
                 and "key 30 pressed" not in person_log
                 and "button 272 pressed" not in person_log)

        ask_shell_control({"op": "focus_window", "id": shared_addr})
        time.sleep(0.2)
        focus_only_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "f",
            "wait_ms": 50,
        })
        time.sleep(0.3)
        shared_log = ev.run("cat /tmp/agent-shared.out")
        ev.check("focusing the shared window without sending keys or buttons does not hold the Agent",
                 focus_only_reply.get("reply") == "input_done" and "key 33 pressed" in shared_log,
                 json.dumps(focus_only_reply))

        start_agent_driver({
            "op": "input_text",
            "thread": "t-check",
            "id": shared_addr,
            # Long burst so the person's key lands while Agent typing is still in flight.
            "text": "b" * 160,
            "wait_ms": 50,
        }, "/tmp/agent-abort.out")
        # Step in only once the paced typing has begun, so the check sees it cut short.
        typing_began = wait_for(ev, "the first paced key in the shared window",
                                lambda: "key 48 pressed" in vm.ssh("cat /tmp/agent-shared.out", check=False).stdout,
                                timeout=10)
        qmp.key("z", True)
        qmp.key("z", False)
        aborted_reply = finish_agent_driver("/tmp/agent-abort.out", "in-flight Agent input_text abort")
        held_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "h",
            "wait_ms": 50,
        })
        shared_during_hold = ev.run("cat /tmp/agent-shared.out")
        ev.check("person key in the shared window aborts in-flight paced input and refuses further ops with stepped_in",
                 aborted_reply.get("reply") == "error" and aborted_reply.get("code") == "stepped_in"
                 and held_reply.get("reply") == "error" and held_reply.get("code") == "stepped_in"
                 and bool(typing_began) and "key 44 pressed" in shared_during_hold
                 and 0 < shared_during_hold.count("key 48 pressed") < 160
                 and "key 35 pressed" not in shared_during_hold,
                 json.dumps({"aborted": aborted_reply, "held": held_reply}))

        time.sleep(2.4)
        after_hold_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "h",
            "wait_ms": 50,
        })
        time.sleep(0.3)
        shared_after_hold = ev.run("cat /tmp/agent-shared.out")
        ev.check("after the quiet period elapses, Agent input succeeds again in the shared window",
                 after_hold_reply.get("reply") == "input_done" and "key 35 pressed" in shared_after_hold,
                 json.dumps(after_hold_reply))

        snap = ask_agent_driver({"op": "snapshot"})
        rect = next((w.get("rect") for w in snap.get("windows", []) if w.get("id") == shared_addr), None) or {}
        clicked = bool(rect)
        if clicked:
            # The tablet spans every display together, and a second one is plugged in.
            displays = snap.get("displays") or [{"x": 0, "y": 0, "width": 1280, "height": 960}]
            left = min(d["x"] for d in displays)
            top = min(d["y"] for d in displays)
            span_w = max(d["x"] + d["width"] for d in displays) - left
            span_h = max(d["y"] + d["height"] for d in displays) - top
            qmp.pointer((rect["x"] + rect["width"] // 2 - left) / span_w,
                        (rect["y"] + rect["height"] // 2 - top) / span_h)
            qmp.click()
        clicked_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "k",
            "wait_ms": 50,
        })
        shared_after_click_hold = ev.run("cat /tmp/agent-shared.out")
        ev.check("a person's click in the shared window holds Agent input with stepped_in",
                 clicked and clicked_reply.get("reply") == "error" and clicked_reply.get("code") == "stepped_in"
                 and shared_after_click_hold.count("button 272 pressed") > shared_after_hold.count("button 272 pressed"),
                 json.dumps({"rect": rect, "reply": clicked_reply}))
        time.sleep(2.4)
        after_click_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "k",
            "wait_ms": 50,
        })
        time.sleep(0.3)
        shared_after_click = ev.run("cat /tmp/agent-shared.out")
        ev.check("after the click's quiet period, Agent input succeeds again in the shared window",
                 after_click_reply.get("reply") == "input_done" and "key 37 pressed" in shared_after_click,
                 json.dumps(after_click_reply))

        qmp.key("meta_l", True)
        qmp.key("esc", True)
        qmp.key("esc", False)
        qmp.key("meta_l", False)
        time.sleep(0.2)
        stopped_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "j",
            "wait_ms": 50,
        })
        shares_after_stop = ask_shell_control({"op": "list_shares"})
        has_allowance = any(
            a.get("thread") == "t-check" and a.get("kind") == "use_window" and a.get("target") == shared_addr
            for a in shares_after_stop.get("allowances", [])
        )
        shared_while_stopped = ev.run("cat /tmp/agent-shared.out")
        ev.check("Super+Escape refuses Agent input with stopped and preserves the active use_window allowance",
                 stopped_reply.get("reply") == "error" and stopped_reply.get("code") == "stopped"
                 and shares_after_stop.get("stopped") is True and has_allowance
                 and "key 36 pressed" not in shared_while_stopped,
                 json.dumps({"stopped_reply": stopped_reply, "shares": shares_after_stop}))

        resume_reply = ask_shell_control({"op": "resume_agent"})
        resumed_key_reply = ask_agent_driver({
            "op": "input_key",
            "thread": "t-check",
            "id": shared_addr,
            "key": "j",
            "wait_ms": 50,
        })
        time.sleep(0.3)
        shared_after_resume = ev.run("cat /tmp/agent-shared.out")
        ev.check("resuming after Super+Escape lets Agent input continue without re-sharing",
                 resume_reply.get("reply") == "ok" and resumed_key_reply.get("reply") == "input_done"
                 and "key 36 pressed" in shared_after_resume,
                 json.dumps({"resume": resume_reply, "key": resumed_key_reply}))

        run_stream_watch_checks(ev, qmp, ask_shell_control, ask_agent_driver, shared_addr, person_addr)
        run_agent_workspace_checks(ev, qmp, ask_shell_control, ask_agent_driver, person_addr)
        run_thread_apps_start_checks(ev, qmp, ask_shell_control, ask_agent_driver, person_addr)
    finally:
        vm.ssh("pkill -f '[c]rowbar-probe' || true", check=False)


def run_stream_watch_checks(ev, qmp, ask_shell_control, ask_agent_driver, shared_addr, person_addr):
    """Exercise ext-image-copy-capture-v1 streaming on a thread's socket:
    standing outline and active_streams in Dark and Light, zero frames on a
    quiet source, and sustained dmabuf/SHM display stream rate."""
    vm = ev.vm
    ev.log()
    ev.log("== capture streams on a thread socket, standing outline, and stream rate")

    # Revoke use_window so the window's baseline capture has no standing use outline.
    ask_shell_control({
        "op": "revoke_share",
        "thread": "t-check",
        "kind": "use_window",
        "target": shared_addr,
    })

    ev.run(f"({AS_SHELL} crowbar-probe agent-surface >/tmp/agent-surface.out 2>&1 &); true")
    wait_for(ev, "shell agent surface",
             lambda: "agent surface mapped" in vm.ssh("cat /tmp/agent-surface.out 2>/dev/null", check=False).stdout)
    ask_shell_control({"op": "focus_agent"})
    time.sleep(0.2)
    qmp.key("x", True)
    qmp.key("x", False)
    time.sleep(0.2)
    grant_win = ask_shell_control({
        "op": "grant_share",
        "thread": "t-check",
        "kind": "window",
        "target": shared_addr,
        "scope": "allowance",
    })
    qmp.key("x", True)
    qmp.key("x", False)
    time.sleep(0.2)
    grant_disp = ask_shell_control({
        "op": "grant_share",
        "thread": "t-check",
        "kind": "display",
        "target": "Virtual-1",
        "scope": "allowance",
    })
    ev.run("pkill -f '[c]rowbar-probe agent-surface' || true")
    time.sleep(0.2)
    ev.check("shell grants window and display allowances for streaming capture",
             grant_win.get("reply") == "ok" and grant_disp.get("reply") == "ok",
             json.dumps({"window": grant_win, "display": grant_disp}))

    sock_reply = ask_agent_driver({"op": "thread_socket", "thread": "t-check"})
    thread_sock = sock_reply.get("path", "")
    ev.check("Agent driver obtains t-check's thread Wayland socket",
             sock_reply.get("reply") == "thread_socket" and thread_sock.startswith(f"{AGENT_THREADS_DIR}/"),
             json.dumps(sock_reply))
    if not thread_sock:
        return

    # Keep focus on person-window so agent-shared's standing watched outline is unmistakable.
    ask_shell_control({"op": "focus_window", "id": person_addr})
    time.sleep(0.2)
    agent_snap = ask_agent_driver({"op": "snapshot"})
    shared_rect = next(
        (w.get("rect") for w in agent_snap.get("windows", []) if w.get("id") == shared_addr),
        None,
    ) or {}

    def top_edge_colors(png_path):
        if not shared_rect:
            return set()
        width, height, rows = guest.png_pixels(png_path)
        sx = min(max(0, shared_rect["x"] + 20), width - 1)
        y0 = max(0, shared_rect["y"] - 4)
        y1 = min(height, shared_rect["y"] + 8)
        return {rows[y][3 * sx:3 * sx + 3].hex() for y in range(y0, y1)}

    themes = [
        (
            "dark",
            {"op": "set_theme", "focused": "#49d7e8", "unfocused": "#364957", "background": "#080d12"},
            "49d7e8",
            "5-watched-dark-before.png",
            "6-watched-dark-after.png",
        ),
        (
            "light",
            {"op": "set_theme", "focused": "#086a78", "unfocused": "#b2c2cc", "background": "#f4f7f9"},
            "086a78",
            "7-watched-light-before.png",
            "8-watched-light-after.png",
        ),
    ]
    for label, theme_op, accent_hex, before_name, after_name in themes:
        ask_shell_control(theme_op)
        time.sleep(0.25)
        before_path = vm.work / f"compositor-{ev.stamp}-{before_name}"
        after_path = vm.work / f"compositor-{ev.stamp}-{after_name}"
        qmp.screendump(before_path, 0)

        out_path = f"/tmp/stream-{label}.out"
        err_path = f"/tmp/stream-{label}.err"
        ev.run(f"rm -f {out_path} {err_path}; ({AS_APP} WAYLAND_DISPLAY={shlex.quote(thread_sock)} "
               f"crowbar-probe stream-watch {shlex.quote(shared_addr)} --hold-ms 3500 "
               f">{out_path} 2>{err_path} &); true")
        watching = wait_for(
            ev,
            f"stream-watch parked ({label})",
            lambda ep=err_path: "watching" in vm.ssh(f"cat {ep} 2>/dev/null", check=False).stdout,
            timeout=10,
        )
        # Wait past Fulcrum's 100 ms stream-promotion grace so the standing outline and active_streams appear.
        time.sleep(0.35)
        shares_during = ask_shell_control({"op": "list_shares"})
        active_during = any(
            s.get("thread") == "t-check" and s.get("kind") == "window" and s.get("target") == shared_addr
            for s in shares_during.get("active_streams", [])
        )
        qmp.screendump(after_path, 0)
        before_colors = top_edge_colors(before_path)
        after_colors = top_edge_colors(after_path)
        outline_drawn = (
            accent_hex not in before_colors
            and "f5fafc" not in before_colors
            and accent_hex in after_colors
            and "f5fafc" in after_colors
        )

        watch_json = wait_for(
            ev,
            f"stream-watch finish ({label})",
            lambda op=out_path: vm.ssh(f"cat {op} 2>/dev/null", check=False).stdout.strip(),
            timeout=15,
        )
        time.sleep(0.25)
        shares_after = ask_shell_control({"op": "list_shares"})
        active_after = bool(shares_after.get("active_streams", []))
        ev.check(
            f"watched window draws standing outline, holds active stream, and clears on close ({label} theme)",
            bool(watching) and active_during and outline_drawn and bool(watch_json) and not active_after,
            json.dumps({
                "during": shares_during.get("active_streams"),
                "after": shares_after.get("active_streams"),
                "before_edge": sorted(before_colors),
                "after_edge": sorted(after_colors),
                "watch": watch_json,
            }),
        )

    ask_shell_control({"op": "set_theme", "focused": "#49d7e8", "unfocused": "#364957", "background": "#080d12"})

    quiet_out = ev.run(
        f"{AS_APP} WAYLAND_DISPLAY={shlex.quote(thread_sock)} "
        f"crowbar-probe stream-watch {shlex.quote(shared_addr)} --quiet-ms 500"
    )
    quiet = json.loads(quiet_out.strip().splitlines()[-1])
    ev.check(
        "an idle watched window produces zero frames while quiet",
        quiet.get("quiet_frames") == 0,
        json.dumps(quiet),
    )

    # QEMU's llvmpipe virtio-gpu falls back to SHM on GBM allocation, so assert dmabuf_offered=True rather than mode=dmabuf.
    ev.run(f"rm -f /tmp/stream-anim.out; ({AS_CLIENT} crowbar-probe animate stream-anim >/tmp/stream-anim.out 2>&1 &); true")
    anim_up = wait_for(
        ev,
        "animating probe window",
        lambda: "animate mapped" in vm.ssh("cat /tmp/stream-anim.out 2>/dev/null", check=False).stdout,
        timeout=10,
    )
    rate_out = ev.run(
        f"{AS_APP} WAYLAND_DISPLAY={shlex.quote(thread_sock)} "
        f"crowbar-probe stream-watch Virtual-1 --seconds 2.0 --mode auto"
    )
    rate = json.loads(rate_out.strip().splitlines()[-1])
    ev.log(
        f"    display stream rate in graphical guest: {rate.get('fps', 0):.2f} fps "
        f"({rate.get('frames')} frames in {rate.get('elapsed_ms')} ms, "
        f"{rate.get('width')}x{rate.get('height')}, mode={rate.get('mode')}, "
        f"dmabuf_offered={rate.get('dmabuf_offered')})"
    )
    ev.check(
        "display stream delivers paced frames with damage on Virtual-1",
        bool(anim_up)
        and rate.get("dmabuf_offered") is True
        and int(rate.get("frames", 0)) > 0
        and rate.get("damage_frames") == rate.get("frames"),
        json.dumps(rate),
    )
    ev.run("pkill -f '[c]rowbar-probe animate' || true", check=False)


AGENT_WINDOW_RGB = "1e6f8c"


def run_agent_workspace_checks(ev, qmp, ask_shell_control, ask_agent_driver, person_addr):
    """A window a thread's program opens lives in that thread's Agent's
    workspace: it takes no keyboard of the person's, the thread uses it with
    no share and goes on while the desktop is locked, and the person goes
    there, and brings it beside their own window and sends it back."""
    from desktop_session import encode_recording

    vm = ev.vm
    ev.log()
    ev.log("== the Agent's workspace: a thread's own windows")
    sock_reply = ask_agent_driver({"op": "thread_socket", "thread": "t-work"})
    thread_sock = sock_reply.get("path", "")
    if not thread_sock:
        ev.check("Agent driver obtains t-work's thread Wayland socket", False, json.dumps(sock_reply))
        return

    ask_shell_control({"op": "set_theme", "focused": "#49d7e8", "unfocused": "#364957", "background": "#080d12"})
    ask_shell_control({"op": "focus_window", "id": person_addr})
    time.sleep(0.3)
    qmp.screendump(vm.work / f"compositor-{ev.stamp}-9-agent-workspace-dark-before.png", 0)

    ev.run(f"rm -f /tmp/agent-page.out; ({AS_APP} WAYLAND_DISPLAY={shlex.quote(thread_sock)} "
           "crowbar-probe inputlog agent-page >/tmp/agent-page.out 2>&1 &); true")
    wait_for(ev, "the thread's window",
             lambda: "window mapped" in vm.ssh("cat /tmp/agent-page.out 2>/dev/null", check=False).stdout)
    time.sleep(0.3)
    opened_path = vm.work / f"compositor-{ev.stamp}-9-agent-workspace-dark-opened.png"
    qmp.screendump(opened_path, 0)
    snap = ask_shell_control({"op": "snapshot"})
    page = next((w for w in snap.get("windows", []) if w.get("title") == "agent-page"), None)
    ev.check("a thread's window opens in its Agent's workspace and the person keeps the keyboard",
             page is not None and page.get("thread") == "t-work" and page.get("workspace") == 0
             and page.get("output") == "" and snap.get("active") == person_addr
             and snap.get("visiting") is None,
             json.dumps(snap))
    if page is None:
        return
    page_addr = page["id"]

    person_before = ev.run("cat /tmp/agent-person.out").count("key 25 pressed")
    qmp.key("p", True)
    qmp.key("p", False)
    time.sleep(0.3)
    person_after = ev.run("cat /tmp/agent-person.out").count("key 25 pressed")
    page_log = ev.run("cat /tmp/agent-page.out")
    ev.check("the person's keys still go to their own window and none to the thread's",
             person_after == person_before + 1 and "key 25 pressed" not in page_log,
             json.dumps({"before": person_before, "after": person_after}))
    before_rows = guest.png_pixels(vm.work / f"compositor-{ev.stamp}-9-agent-workspace-dark-before.png")[2]
    opened_rows = guest.png_pixels(opened_path)[2]
    changed = sum(1 for a, b in zip(before_rows, opened_rows) if a != b)
    ev.check("the thread's window is not drawn on the person's display",
             len(before_rows) == len(opened_rows) and changed == 0, f"{changed} rows changed")

    typed = ask_agent_driver({"op": "input_text", "thread": "t-work", "id": page_addr, "text": "ab", "wait_ms": 50})
    time.sleep(0.3)
    page_log = ev.run("cat /tmp/agent-page.out")
    ev.check("the thread types into its own window with no share, at full speed out of sight",
             typed.get("reply") == "input_done" and "key 30 pressed" in page_log and "key 48 pressed" in page_log,
             json.dumps(typed))
    other = ask_agent_driver({"op": "input_text", "thread": "t-check", "id": page_addr, "text": "x", "wait_ms": 50})
    ev.check("another thread is refused the window with not_shared",
             other.get("reply") == "error" and other.get("code") == "not_shared", json.dumps(other))

    locked = ask_shell_control({"op": "lock"})
    time.sleep(0.3)
    locked_typed = ask_agent_driver({"op": "input_text", "thread": "t-work", "id": page_addr, "text": "c", "wait_ms": 50})
    held = ask_agent_driver({"op": "input_text", "thread": "t-work", "id": person_addr, "text": "c", "wait_ms": 50})
    watched = ev.run(f"{AS_APP} WAYLAND_DISPLAY={shlex.quote(thread_sock)} "
                     f"crowbar-probe stream-watch {shlex.quote(page_addr)} --seconds 0.5 --mode shm", check=False)
    try:
        watched_json = json.loads(watched.strip().splitlines()[-1])
    except (ValueError, IndexError):
        watched_json = {}
    time.sleep(0.3)
    page_log = ev.run("cat /tmp/agent-page.out")
    unlocked = ask_shell_control({"op": "unlock"})
    ev.check("locked, the thread types into and captures its own window and is held from the person's",
             locked.get("reply") == "ok" and locked_typed.get("reply") == "input_done"
             and "key 46 pressed" in page_log and watched_json.get("width") == 480
             and held.get("reply") == "error" and held.get("code") == "locked"
             and unlocked.get("reply") == "ok",
             json.dumps({"typed": locked_typed, "held": held, "watched": watched_json}))

    themes = [
        ("dark", {"op": "set_theme", "focused": "#49d7e8", "unfocused": "#364957", "background": "#080d12"},
         "080d12"),
        ("light", {"op": "set_theme", "focused": "#086a78", "unfocused": "#b2c2cc", "background": "#f4f7f9"},
         "f4f7f9"),
    ]
    for label, theme_op, canvas_hex in themes:
        ask_shell_control(theme_op)
        ask_shell_control({"op": "focus_workspace", "id": 1})
        time.sleep(0.3)
        if label == "light":
            qmp.screendump(vm.work / f"compositor-{ev.stamp}-10-agent-workspace-light-before.png", 0)
        shown = ask_shell_control({"op": "show_agent_workspace", "thread": "t-work"})
        time.sleep(0.4)
        path = vm.work / f"compositor-{ev.stamp}-11-agent-workspace-{label}-after.png"
        qmp.screendump(path, 0)
        width, height, rows = guest.png_pixels(path)
        corner = rows[2][3 * 2:3 * 2 + 3].hex()
        seen = {rows[y][3 * x:3 * x + 3].hex() for y in range(0, height, 20) for x in range(0, width, 20)}
        visiting = ask_shell_control({"op": "snapshot"})
        ev.check(f"the person goes to the Agent's workspace, drawn at its own size on the canvas ({label} theme)",
                 shown.get("reply") == "ok" and visiting.get("visiting") == "t-work"
                 and AGENT_WINDOW_RGB in seen and corner == canvas_hex,
                 json.dumps({"reply": shown, "corner": corner, "visiting": visiting.get("visiting")}))
    ask_shell_control({"op": "set_theme", "focused": "#49d7e8", "unfocused": "#364957", "background": "#080d12"})

    started = time.monotonic()
    glided = ask_agent_driver({"op": "input_click", "thread": "t-work", "id": page_addr, "x": 400, "y": 260,
                               "wait_ms": 50})
    glide_ms = (time.monotonic() - started) * 1000
    ev.check("in the Agent's workspace the person looks at, the Agent's pointer is paced",
             glided.get("reply") == "input_done" and glide_ms >= 120, json.dumps({"ms": round(glide_ms)}))

    frames = vm.work / f"agent-workspace-frames-{ev.stamp}"
    frames.mkdir(parents=True, exist_ok=True)
    shot = [0]

    def frame():
        qmp.screendump(frames / f"frame-{shot[0]:03d}.png", 0)
        shot[0] += 1

    agent_snap = ask_agent_driver({"op": "snapshot"})
    rect = next((w.get("rect") for w in agent_snap.get("windows", []) if w.get("id") == page_addr), None) or {}
    frame()
    if rect:
        qmp.pointer((rect["x"] + 60) / 1280, (rect["y"] + 60) / 960)
        qmp.click()
    frame()
    qmp.key("meta_l", True)
    qmp.key("shift", True)
    qmp.key("1", True)
    qmp.key("1", False)
    qmp.key("shift", False)
    qmp.key("meta_l", False)
    frame()
    qmp.key("meta_l", True)
    qmp.key("1", True)
    qmp.key("1", False)
    qmp.key("meta_l", False)
    time.sleep(0.3)
    frame()
    beside = ask_shell_control({"op": "snapshot"})
    moved = next((w for w in beside.get("windows", []) if w.get("id") == page_addr), {})
    start_agent = (
        "import socket, sys\n"
        "s = socket.socket(socket.AF_UNIX)\n"
        "s.settimeout(30)\n"
        "s.connect('/tmp/agent-driver.sock')\n"
        "s.sendall((sys.argv[1] + '\\n').encode())\n"
        "print(s.makefile('rb').readline().decode().strip())\n"
    )
    body = format_driver_cmd({"op": "input_text", "thread": "t-work", "id": page_addr, "text": "beside you",
                              "wait_ms": 50})
    ev.run(f"rm -f /tmp/agent-beside.out; (python3 -c {shlex.quote(start_agent)} {shlex.quote(body)} "
           ">/tmp/agent-beside.out 2>&1 &); true")
    for _ in range(4):
        time.sleep(0.12)
        frame()
    beside_typed = wait_for(ev, "the Agent's typing beside the person",
                            lambda: vm.ssh("cat /tmp/agent-beside.out 2>/dev/null", check=False).stdout.strip())
    ev.check("a thread's window brought to the person's workspace keeps its thread, and the thread types "
             "into it with no share at a pace they can follow",
             moved.get("workspace") == 1 and moved.get("thread") == "t-work" and beside.get("visiting") is None
             and '"input_done"' in (beside_typed or ""),
             json.dumps({"window": moved, "typed": beside_typed}))
    if rect:
        moved_rect = next((w.get("rect") for w in ask_agent_driver({"op": "snapshot"}).get("windows", [])
                           if w.get("id") == page_addr), None) or rect
        qmp.pointer((moved_rect["x"] + 60) / 1280, (moved_rect["y"] + 60) / 960)
        qmp.click()
    qmp.key("meta_l", True)
    qmp.key("shift", True)
    qmp.key("0", True)
    qmp.key("0", False)
    qmp.key("shift", False)
    qmp.key("meta_l", False)
    time.sleep(0.3)
    frame()
    frame()
    back = ask_shell_control({"op": "snapshot"})
    returned = next((w for w in back.get("windows", []) if w.get("id") == page_addr), {})
    ev.check("Super+Shift+0 sends the thread's window back to its Agent's workspace",
             returned.get("workspace") == 0 and returned.get("thread") == "t-work", json.dumps(returned))
    recording = vm.work / f"compositor-{ev.stamp}-12-agent-window-beside.mp4"
    try:
        encode_recording(frames, recording)
        ev.log(f"    recording: {recording.name} ({shot[0]} frames)")
    except (OSError, subprocess.SubprocessError) as error:
        ev.log(f"    recording not encoded: {error}")
    ev.run("pkill -f '[c]rowbar-probe inputlog agent-page' || true", check=False)


def run_thread_apps_start_checks(ev, qmp, ask_shell_control, ask_agent_driver, person_addr):
    """A thread's `crowbar apps start` starts the app on the thread's own
    socket and in its control group, so its window opens in the thread's
    Agent's workspace and the person keeps the keyboard. With `for: person` it
    starts the person's app through Base's launcher, on the person's
    workspace, and a window that maps while the person types leaves their
    keyboard where it is (#612)."""
    vm = ev.vm
    ev.log()
    ev.log("== a thread's crowbar apps start: its Agent's workspace, or the person's with for: person (#612)")
    thread = "t-apps"
    thread_cg = f"/sys/fs/cgroup/crowbar-lever/threads/{thread}"
    person_sock = f"/run/user/{PERSON_UID}/crowbar-launcher/socket"
    apps_dir = f"/home/{PERSON}/.local/share/applications"
    sock_reply = ask_agent_driver({"op": "thread_socket", "thread": thread})
    thread_sock = sock_reply.get("path", "")
    if not thread_sock:
        ev.check(f"Agent driver obtains {thread}'s thread Wayland socket", False, json.dumps(sock_reply))
        return

    def start(app, *extra):
        """Runs `crowbar apps start` as the thread: in its control group, with
        its ID and its own socket, as Lever runs it."""
        command = (f"chpst -u {PERSON}:{PERSON} env HOME=/home/{PERSON} XDG_RUNTIME_DIR=/run/user/{PERSON_UID} "
                   f"PATH=/usr/local/bin:/usr/bin:/bin CROWBAR_THREAD_ID={thread} "
                   f"WAYLAND_DISPLAY={shlex.quote(thread_sock)} /usr/local/bin/crowbar apps start {app} "
                   f"{' '.join(extra)} --json")
        out = ev.run(f"sh -c 'printf \"%s\\n\" \"$$\" > {thread_cg}/cgroup.procs && exec {command}'",
                     check=False)
        try:
            return json.loads(out)
        except ValueError:
            return {"output": out}

    def process(title):
        """The probe that opened `title`: its control group and its socket."""
        pid = ev.run(f"pgrep -f '[c]rowbar-probe inputlog {title}' | head -n 1", check=False).strip()
        if not pid.isdigit():
            return {}
        env = ev.run(f"tr '\\0' '\\n' < /proc/{pid}/environ", check=False).splitlines()
        display = next((line.split("=", 1)[1] for line in env if line.startswith("WAYLAND_DISPLAY=")), "")
        return {"cgroup": ev.run(f"cat /proc/{pid}/cgroup", check=False).strip(), "display": display}

    def window(title):
        snap = ask_shell_control({"op": "snapshot"})
        windows = snap.get("windows", [])
        found = next((w for w in windows if w.get("title") == title), {})
        order = [w.get("title") for w in windows]
        return snap, found, order

    try:
        ev.run("sv up crowbar-launcher")
        wait_for(ev, "Base's launcher person socket",
                 lambda: vm.ssh(f"test -S {person_sock} && echo ready", check=False).stdout.strip() == "ready")
        ev.run(f"chpst -u {PERSON}:{PERSON} mkdir -p {thread_cg}")
        ev.run("printf '#!/bin/sh\\nexec crowbar-probe inputlog \"$1\" >\"/tmp/$1.out\" 2>&1\\n' "
               "> /tmp/cb-thread-app.sh && chmod 0755 /tmp/cb-thread-app.sh")
        for title in ("thread-app", "person-app"):
            ev.run(f"rm -f /tmp/{title}.out; chpst -u {PERSON}:{PERSON} sh -c 'mkdir -p {apps_dir} && "
                   f"printf \"[Desktop Entry]\\nType=Application\\nName={title}\\n"
                   f"Exec=/bin/sh /tmp/cb-thread-app.sh {title}\\n\" > {apps_dir}/cb-{title}.desktop'")
        ask_shell_control({"op": "focus_workspace", "id": 1})
        ask_shell_control({"op": "focus_window", "id": person_addr})
        time.sleep(0.3)

        started = start("cb-thread-app.desktop")
        mapped = wait_for(ev, "the thread's app",
                          lambda: "window mapped" in vm.ssh("cat /tmp/thread-app.out 2>/dev/null", check=False).stdout)
        snap, app, _ = window("thread-app")
        ev.check("a thread's crowbar apps start opens the app in its Agent's workspace, and the person keeps the keyboard",
                 started.get("for") == "agent" and bool(mapped) and app.get("thread") == thread
                 and app.get("workspace") == 0 and snap.get("active") == person_addr,
                 json.dumps({"reply": started, "window": app, "active": snap.get("active")}))
        proc = process("thread-app")
        ev.check("the thread's app runs in the thread's control group, on the thread's socket",
                 f"/crowbar-lever/threads/{thread}" in proc.get("cgroup", "") and proc.get("display") == thread_sock,
                 json.dumps(proc))
        heard_before = ev.run("cat /tmp/agent-person.out").count("key 25 pressed")
        qmp.key("p", True)
        qmp.key("p", False)
        time.sleep(0.3)
        ev.check("the person's next key goes to their own window, not the thread's app",
                 ev.run("cat /tmp/agent-person.out").count("key 25 pressed") == heard_before + 1
                 and "key 25 pressed" not in ev.run("cat /tmp/thread-app.out"))

        heard_before = ev.run("cat /tmp/agent-person.out").count("key 30 pressed")
        qmp.key("a", True)
        try:
            started = start("cb-person-app.desktop", "--for", "person")
            mapped = wait_for(ev, "the person's app",
                              lambda: "window mapped" in vm.ssh("cat /tmp/person-app.out 2>/dev/null",
                                                                check=False).stdout)
            snap, app, order = window("person-app")
        finally:
            qmp.key("a", False)
        time.sleep(0.3)
        person_log = ev.run("cat /tmp/agent-person.out")
        ev.check("with for: person, a thread starts the person's app on the person's workspace",
                 started.get("for") == "person" and bool(mapped) and app.get("thread") is None
                 and app.get("workspace") == 1,
                 json.dumps({"reply": started, "window": app}))
        ev.check("while the person types, it opens beneath the window they type into, wants attention, "
                 "and their keys stay where they were",
                 snap.get("active") == person_addr and app.get("attention") is True
                 and "person-window" in order and order.index("person-window") > order.index("person-app")
                 and person_log.count("key 30 pressed") == heard_before + 1
                 and "key 30" not in ev.run("cat /tmp/person-app.out"),
                 json.dumps({"active": snap.get("active"), "window": app, "order": order}))
        proc = process("person-app")
        ev.check("the person's app runs outside the thread's control group, on the person's socket",
                 bool(proc) and f"/crowbar-lever/threads/{thread}" not in proc.get("cgroup", "")
                 and proc.get("display") == "wayland-0",
                 json.dumps(proc))
        ev.check("Fulcrum logs the thread's start and the window that left the keyboard alone",
                 f"windows: {thread} is starting an app" in ev.compositor_log()
                 and "it leaves their keyboard where it is" in ev.compositor_log())
    finally:
        ev.run("pkill -f '[c]rowbar-probe inputlog (thread|person)-app'; "
               f"rm -f /tmp/cb-thread-app.sh /tmp/thread-app.out /tmp/person-app.out "
               f"{apps_dir}/cb-thread-app.desktop {apps_dir}/cb-person-app.desktop; true", check=False)
        ev.run(f"rmdir {thread_cg} 2>/dev/null || true", check=False)
        ev.run("sv down crowbar-launcher", check=False)


if __name__ == "__main__":
    raise SystemExit(main())
