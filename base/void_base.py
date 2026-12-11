#!/usr/bin/env python3
"""The CrowbarOS base: plain Void Linux and the desktop, built rootless and booted under UEFI.

Stdlib only, no sudo. Root-owned work happens inside `unshare -r` user
namespaces. Downloads are shared with the earlier lab in ~/.cache/crowbaros/void;
the roots, the build, the disk, VM runtime files, and boot logs live in
<repo>/.lab/base.

The desktop (Fulcrum, the shell, Files, and Studio Settings) is built in a
Void build root of its own, so it links Void's own libraries, and goes into
the image with its runit services from desktop/.

    void_base.py build [--force] [--lab-account]
                                   install the Void roots, build the desktop, and write the boot disk
    void_base.py boot [--window]   boot a fresh copy of the disk and wait for it
    void_base.py ssh [CMD]         run a command in the guest as root
    void_base.py console           attach to the guest's serial console
    void_base.py stop              power the guest off
    void_base.py check             build, boot, check, record, and power off
    void_base.py root save|restore ARCHIVE
                                   pack the finished Void root, or unpack one in its place
    void_base.py root key          name what installs the Void root, as CI's cache keys it
"""
import argparse
from datetime import datetime, timezone
import hashlib
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import boot_checks as boot_checks_mod  # noqa: E402
import image  # noqa: E402
import rootfs  # noqa: E402
import vm  # noqa: E402

ROOT = rootfs.ROOT
CFG = rootfs.CFG
WORK = rootfs.WORK
BASE_DISK = image.BASE_DISK
DISK = WORK / "disk.raw"
NVRAM = WORK / "nvram.fd"
KEY = image.KEY
SERIAL_SOCK = WORK / "serial.sock"
SERIAL_LOG = WORK / "serial.log"
MONITOR_SOCK = WORK / "monitor.sock"
PIDFILE = WORK / "qemu.pid"
SSH_CONTROLS = Path(tempfile.gettempdir()) / (
    f"crowbaros-base-{hashlib.sha256(os.fsencode(WORK.resolve())).hexdigest()[:16]}"
)
LAB_ACCOUNT = image.LAB_ACCOUNT
PERSON_UID = image.PERSON_UID

run = rootfs.run
sha256 = rootfs.sha256
binaries = image.binaries
preflight = image.preflight
qemu = vm.qemu_command
boot_checks = boot_checks_mod.boot_checks


def running():
    return vm.pid_running(PIDFILE)


def launch(window):
    """Start QEMU on a fresh copy of the base disk, with UEFI firmware."""
    image.preflight(vm=True)
    if running():
        raise SystemExit("The guest is already running; `void_base.py stop` first")
    if not BASE_DISK.exists():
        raise SystemExit("No base disk; run `void_base.py build` first")
    DISK.unlink(missing_ok=True)
    vm.prepare_disk(BASE_DISK, DISK, NVRAM, CFG, copy_fn=run)
    for path in (SERIAL_SOCK, SERIAL_LOG, MONITOR_SOCK, PIDFILE, WORK / "known_hosts"):
        path.unlink(missing_ok=True)
    vm.close_ssh_controls(SSH_CONTROLS)
    SSH_CONTROLS.mkdir(mode=0o700, exist_ok=True)
    # GTK blanks the cursor after fullscreen, grab, or mouse change; show-cursor falls back to the host cursor.
    display = ["-display", "gtk,show-cursor=on"] if window else ["-display", "none"]
    # GTK plugs every connector and the tablet spans all displays, so single-window mode uses one output.
    outputs = 1 if window else 2
    run(*qemu("crowbaros-base", DISK, NVRAM, CFG["ssh_port"], outputs=outputs),
        "-chardev", f"socket,id=ser0,path={SERIAL_SOCK},server=on,wait=off,logfile={SERIAL_LOG}",
        "-serial", "chardev:ser0",
        "-monitor", f"unix:{MONITOR_SOCK},server=on,wait=off",
        *display, "-daemonize", "-pidfile", PIDFILE)
    return time.monotonic()


def serial_text():
    try:
        return SERIAL_LOG.read_text(errors="replace")
    except FileNotFoundError:
        return ""


def wait_for(predicate, timeout, what):
    try:
        vm.wait_for(predicate, running, timeout, what, SERIAL_LOG)
    except RuntimeError as error:
        raise SystemExit(str(error))


def ssh_args(user="root"):
    return vm.ssh_args(KEY, CFG["ssh_port"], WORK / "known_hosts", user)


def ssh(command, timeout=60, user="root"):
    control_path = vm.ssh_control_path(SSH_CONTROLS, user) if SSH_CONTROLS.is_dir() else None
    return vm.ssh_run(KEY, CFG["ssh_port"], WORK / "known_hosts", command, user=user,
                      timeout=timeout, control_path=control_path)


def ssh_up():
    try:
        return ssh("true", timeout=15).returncode == 0
    except subprocess.TimeoutExpired:
        return False


def boot(window=False):
    started = launch(window)
    wait_for(lambda: "login:" in serial_text(), 180, "the login prompt on the serial console")
    to_login = time.monotonic() - started
    wait_for(ssh_up, 60, "SSH")
    print(f"Booted to a login prompt in {to_login:.1f}s, and SSH answers.")
    print(f"  {sys.argv[0]} ssh        a root shell")
    print(f"  {sys.argv[0]} console    the serial console (Ctrl-] to leave)")
    print(f"  {sys.argv[0]} stop       power off")
    return to_login


def monitor(command):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(str(MONITOR_SOCK))
        sock.sendall(command.encode() + b"\n")
        time.sleep(0.5)


def stop():
    if not running():
        print("The guest is not running")
        return

    def poweroff():
        if not ssh_up():
            return False
        ssh("poweroff", timeout=15)
        return True

    def fallback_quit(pid):
        try:
            monitor("quit")
        except OSError:
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass

    try:
        result = vm.stop_guest(PIDFILE, running, poweroff, fallback_quit)
    finally:
        vm.close_ssh_controls(SSH_CONTROLS)
        shutil.rmtree(SSH_CONTROLS, ignore_errors=True)
    if result is None:
        print("The guest is not running")
        return
    pid, stopped = result
    if not stopped:
        raise SystemExit(f"The guest (pid {pid}) is still running")
    print(f"Powered off the guest (pid {pid})")


def run_checks(checks, lines):
    """Runs each check in the guest, records it in `lines`, and returns how
    many failed."""
    failed = 0
    for name, user, command, ok in checks:
        result = ssh(command, timeout=120, user=user)
        passed = result.returncode == 0 and ok(result.stdout)
        failed += not passed
        lines.append(f"{'PASS' if passed else 'FAIL'}: {name}")
        lines += [f"    $ {l}" for l in command.splitlines()] + [f"    {l}" for l in result.stdout.strip().splitlines()]
        if result.stderr.strip():
            lines += [f"    ! {l}" for l in result.stderr.strip().splitlines()]
    return failed


def panic_and_come_back():
    """Forces a kernel panic in the guest, and returns how long it took to
    come back to a login prompt with SSH answering, or None when it did not."""
    logins = serial_text().count("login:")
    started = time.monotonic()
    try:
        ssh(boot_checks_mod.PANIC, timeout=20)
    except subprocess.TimeoutExpired:
        pass
    vm.close_ssh_controls(SSH_CONTROLS)
    try:
        wait_for(lambda: serial_text().count("login:") > logins, 300, "the login prompt after a kernel panic")
        to_login = time.monotonic() - started
        wait_for(ssh_up, 60, "SSH after a kernel panic")
    except SystemExit as error:
        print(error, file=sys.stderr)
        return None
    return to_login


def installed_packages():
    """The packages installed in the guest, one `xbps-query -l` line each, or
    a line that says why they could not be listed."""
    try:
        result = ssh("xbps-query -l", timeout=60)
    except subprocess.TimeoutExpired:
        return ["(xbps-query -l did not finish in 60s)"]
    except (OSError, ValueError) as error:
        return [f"(xbps-query -l could not run: {error})"]
    if result.returncode != 0:
        return [f"(xbps-query -l failed with status {result.returncode}: {result.stderr.strip()})"]
    return result.stdout.splitlines()


def check():
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    head = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True,
                          capture_output=True).stdout.strip()
    image.preflight(vm=True, build=True)
    image.build(force=False, lab_account=True)
    # Hash the immutable base disk concurrently while its copy boots.
    hashed = {}

    def hash_image():
        try:
            hashed["sha256"] = sha256(BASE_DISK)
        except OSError as error:
            hashed["error"] = error
    # Daemon thread so a failed boot or Ctrl-C exits without waiting for the 8 GB hash.
    hashing = threading.Thread(target=hash_image, daemon=True)
    hashing.start()
    to_login = boot()
    hashing.join()
    if "error" in hashed:
        try:
            stop()
        except SystemExit as stop_error:
            print(stop_error, file=sys.stderr)
        raise SystemExit(f"Could not hash {BASE_DISK}: {hashed['error']}")
    lines = [f"CrowbarOS base boot check, {stamp}, commit {head}",
             f"disk sha256 {hashed['sha256']}", f"login prompt after {to_login:.1f}s", ""]
    checks = boot_checks()
    after_a_panic = boot_checks_mod.checks_after_a_panic()
    failed = run_checks(checks, lines)
    packages = installed_packages()
    came_back = panic_and_come_back()
    lines.append(f"{'PASS' if came_back else 'FAIL'}: the guest comes back from a kernel panic"
                 + (f", to a login prompt in {came_back:.1f}s" if came_back else ""))
    failed += run_checks(after_a_panic, lines) if came_back else 1 + len(after_a_panic)
    total = len(checks) + 1 + len(after_a_panic)
    stop_error = None
    try:
        stop()
    except SystemExit as error:
        stop_error = error
    lines += ["", f"{total - failed} of {total} checks passed", "",
              "--- serial console ---", serial_text(), "",
              "--- installed packages ---", *packages]
    log = WORK / f"boot-{stamp}.log"
    log.write_text("\n".join(lines))
    print("\n".join(l for l in lines[:lines.index("--- serial console ---")]))
    print(f"Log: {log}")
    if stop_error is not None:
        raise stop_error
    if failed:
        raise SystemExit(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    build_parser = sub.add_parser("build")
    build_parser.add_argument("--force", action="store_true", help="install the Void roots again")
    build_parser.add_argument("--lab-account", action="store_true",
                              help="make the lab account and ignore the account file, and add the lab's "
                                   "packages, as the checks do")
    sub.add_parser("boot").add_argument("--window", action="store_true",
                                        help="also show the guest's screen in a window")
    sub.add_parser("ssh").add_argument("command", nargs=argparse.REMAINDER)
    sub.add_parser("console")
    sub.add_parser("stop")
    sub.add_parser("check")
    root_parser = sub.add_parser("root", help="pack the finished Void root into an archive, "
                                              "or unpack one in its place, as CI's cache does")
    root_parser.add_argument("action", choices=["save", "restore", "key"])
    root_parser.add_argument("archive", type=Path, nargs="?")
    args = parser.parse_args()
    if args.cmd == "root" and (args.archive is None) != (args.action == "key"):
        parser.error("`root save` and `root restore` take an archive, and `root key` takes none")
    if args.cmd == "build":
        image.build(args.force, args.lab_account)
    elif args.cmd == "boot":
        boot(args.window)
    elif args.cmd == "ssh":
        os.execvp("ssh", ssh_args() + ([" ".join(args.command)] if args.command else []))
    elif args.cmd == "console":
        if not shutil.which("socat"):
            raise SystemExit("The console needs socat (package socat)")
        os.execvp("socat", ["socat", "-,raw,echo=0,escape=0x1d", f"UNIX-CONNECT:{SERIAL_SOCK}"])
    elif args.cmd == "stop":
        stop()
    elif args.cmd == "check":
        check()
    elif args.cmd == "root" and args.action == "key":
        print(rootfs.root_key())
    elif args.cmd == "root":
        rootfs.save_root(args.archive) if args.action == "save" else rootfs.restore_root(args.archive)


if __name__ == "__main__":
    main()
