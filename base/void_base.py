#!/usr/bin/env python3
"""The CrowbarOS base: plain Void Linux and the desktop, built rootless and booted under UEFI.

Stdlib only, no sudo. Root-owned work happens inside `unshare -r` user
namespaces. Downloads are shared with the earlier lab in ~/.cache/crowbaros/void;
the roots, the build, the disk, VM runtime files, and boot logs live in
<repo>/.lab/base. The persistent guest lives in <repo>/.local/vms/base.

The desktop (Fulcrum, the shell, Files, and Studio Settings) is built in a
Void build root of its own, so it links Void's own libraries, and goes into
the image with its runit services from desktop/.

    void_base.py build [--force] [--lab-account] [--without-murmuration | --murmuration-pair DIRECTORY --murmuration-record FILE]
                                   install the Void roots, build the desktop, and write the boot disk
    void_base.py boot [--clean | --persistent] [--window]
                                   boot a clean copy (default) or keep a guest across boots
    void_base.py ssh [--person] [CMD]
                                   run a command as root or the desktop account
    void_base.py console           attach to the guest's serial console
    void_base.py stop              power the guest off
    void_base.py check [--without-murmuration | --murmuration-pair DIRECTORY --murmuration-record FILE]
                                   build, boot, check, record, and power off
    void_base.py root save|restore ARCHIVE
                                   pack the finished Void root, or unpack one in its place
    void_base.py root key          name what installs the Void root, as CI's cache keys it
"""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import fcntl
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

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import boot_checks as boot_checks_mod
import capacity
import image
import rootfs
import vm

HERE = rootfs.HERE
ROOT = rootfs.ROOT
CFG = rootfs.CFG
WORK = rootfs.WORK
BASE_DISK = image.BASE_DISK
DISK = WORK / "disk.raw"
NVRAM = WORK / "nvram.fd"
PERSISTENT = ROOT / ".local/vms/base"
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


@contextmanager
def guest_lock():
    WORK.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (WORK / "guest.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("Another boot, check or shutdown is in progress.")
        yield


def guest_disks(persistent):
    if persistent and os.path.lexists(PERSISTENT):
        for name in (DISK.name, NVRAM.name, KEY.name, "known_hosts"):
            path = PERSISTENT / name
            if not path.is_file() or (name != "known_hosts" and not path.stat().st_size):
                raise SystemExit(f"The persistent guest is incomplete. Restore {path} before booting.")
        return PERSISTENT / DISK.name, PERSISTENT / NVRAM.name
    if not BASE_DISK.is_file() or not BASE_DISK.stat().st_size:
        raise SystemExit("No base disk; run `void_base.py build` first")
    if not persistent:
        DISK.unlink(missing_ok=True)
        NVRAM.unlink(missing_ok=True)
        vm.prepare_disk(BASE_DISK, DISK, NVRAM, CFG, copy_fn=run)
        return DISK, NVRAM
    if not KEY.is_file() or not KEY.stat().st_size:
        raise SystemExit("Missing the image's SSH key. Run `void_base.py build` first.")
    print("Creating a persistent guest from the latest build. Use only a personal image for real sign-ins.")
    PERSISTENT.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=PERSISTENT.parent, prefix="base-") as tmp:
        stage = Path(tmp)
        cfg = dict(CFG, disk_gib=CFG["persistent_disk_gib"])
        vm.prepare_disk(BASE_DISK, stage / DISK.name, stage / NVRAM.name, cfg, copy_fn=run)
        shutil.copyfile(KEY, stage / KEY.name)
        (stage / "known_hosts").touch()
        for path in stage.iterdir():
            path.chmod(0o600)
        stage.rename(PERSISTENT)
    return PERSISTENT / DISK.name, PERSISTENT / NVRAM.name


def launch(window, persistent=False):
    """Start QEMU with the disk and firmware for the selected boot mode."""
    image.preflight(vm=True)
    if running():
        raise SystemExit("The guest is already running; `void_base.py stop` first")
    disk, nvram = guest_disks(persistent)
    for path in (SERIAL_SOCK, SERIAL_LOG, MONITOR_SOCK, PIDFILE, WORK / "persistent"):
        path.unlink(missing_ok=True)
    vm.close_ssh_controls(SSH_CONTROLS)
    SSH_CONTROLS.mkdir(mode=0o700, exist_ok=True)
    if persistent:
        WORK.chmod(0o700)
        (WORK / "persistent").touch()
        SERIAL_LOG.touch(mode=0o600)
        print(f"Persistent guest at {PERSISTENT}. Shut down in the guest or use `void_base.py stop`.")
    else:
        (WORK / "known_hosts").unlink(missing_ok=True)
        print("Clean guest. The next clean boot discards changes to this copy.")
    # GTK blanks the cursor after fullscreen, grab, or mouse change; show-cursor falls back to the host cursor.
    gtk = "gtk,show-cursor=on" + (",window-close=off" if persistent else "")
    display = ["-display", gtk if window else "none"]
    # GTK plugs every connector and the tablet spans all displays, so single-window mode uses one output.
    outputs = 1 if window else 2
    name = "crowbaros-base-persistent" if persistent else "crowbaros-base-clean"
    run(*qemu(name, disk, nvram, CFG["ssh_port"], outputs=outputs, persistent=persistent),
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


def ssh_files():
    if (WORK / "persistent").exists():
        return PERSISTENT / KEY.name, PERSISTENT / "known_hosts"
    return KEY, WORK / "known_hosts"


def ssh_args(user="root"):
    key, hosts = ssh_files()
    return vm.ssh_args(key, CFG["ssh_port"], hosts, user)


def ssh(command, timeout=60, user="root"):
    control_path = vm.ssh_control_path(SSH_CONTROLS, user) if SSH_CONTROLS.is_dir() else None
    key, hosts = ssh_files()
    return vm.ssh_run(key, CFG["ssh_port"], hosts, command, user=user,
                      timeout=timeout, control_path=control_path)


def desktop_account():
    try:
        result = ssh(f"id -nu {PERSON_UID}")
    except subprocess.TimeoutExpired:
        raise SystemExit("Timed out waiting for SSH to look up the desktop account.")
    if result.returncode and result.stderr:
        raise SystemExit(f"Could not look up the desktop account over SSH. {result.stderr.strip()}")
    user = result.stdout.strip()
    if result.returncode or user == "root" or not image.ACCOUNT_NAME.fullmatch(user):
        raise SystemExit("Could not find the desktop account in the running guest.")
    return user


def ssh_up():
    try:
        return ssh("true", timeout=15).returncode == 0
    except subprocess.TimeoutExpired:
        return False


def boot(window=False, persistent=False, space=None):
    started = launch(window, persistent)
    if space:
        space.follow(int(PIDFILE.read_text()))
    wait_for(lambda: "login:" in serial_text(), 180, "the login prompt on the serial console")
    to_login = time.monotonic() - started
    wait_for(ssh_up, 60, "SSH")
    print(f"Booted to a login prompt in {to_login:.1f}s, and SSH answers.")
    print(f"  {sys.argv[0]} ssh            a root shell")
    print(f"  {sys.argv[0]} ssh --person   the desktop account")
    print(f"  {sys.argv[0]} console        the serial console (Ctrl-] to leave)")
    print(f"  {sys.argv[0]} stop           power off")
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
        if (WORK / "persistent").exists():
            raise SystemExit("The persistent guest did not power off. Shut it down in the guest "
                             "or retry `void_base.py stop` when SSH answers.")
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
        lines.extend(f"    $ {line}" for line in command.splitlines())
        lines.extend(f"    {line}" for line in result.stdout.strip().splitlines())
        lines.extend(f"    ! {line}" for line in result.stderr.strip().splitlines())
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


def check(murmuration_pair=None, murmuration_record=None, without_murmuration=False):
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    head = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True,
                          capture_output=True).stdout.strip()
    image.preflight(vm=True, build=True)
    image.build(force=False, lab_account=True, murmuration_pair=murmuration_pair,
                murmuration_record=murmuration_record, without_murmuration=without_murmuration)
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
    space = capacity.reserve("guest", place=ROOT)
    to_login = boot(space=space)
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
    if not without_murmuration:
        checks.extend(boot_checks_mod.murmuration_checks())
        after_a_panic.extend(boot_checks_mod.murmuration_after_restart())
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
    if not running():
        space.release()
    lines += ["", f"{total - failed} of {total} checks passed", "",
              "--- serial console ---", serial_text(), "",
              "--- installed packages ---", *packages]
    log = WORK / f"boot-{stamp}.log"
    log.write_text("\n".join(lines))
    print("\n".join(lines[:lines.index("--- serial console ---")]))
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
    check_parser = sub.add_parser("check")
    for command in (build_parser, check_parser):
        command.add_argument("--without-murmuration", action="store_true",
                             help="omit the Fjord screensaver and skip its download")
        command.add_argument("--murmuration-pair", type=Path, metavar="DIRECTORY",
                             help="use a staged Void player and offline pack in place of the pinned release")
        command.add_argument("--murmuration-record", type=Path, metavar="FILE",
                             help="independent trusted Void build record for --murmuration-pair")
    boot_parser = sub.add_parser("boot")
    modes = boot_parser.add_mutually_exclusive_group()
    modes.add_argument("--clean", action="store_true", help="start a fresh copy of the latest build (default)")
    modes.add_argument("--persistent", action="store_true", help="create a private guest once and reuse it")
    boot_parser.add_argument("--window", action="store_true", help="show the guest's screen in a window")
    ssh_parser = sub.add_parser("ssh")
    ssh_parser.add_argument("--person", action="store_true", help="use the guest's desktop account")
    ssh_parser.add_argument("command", nargs=argparse.REMAINDER)
    sub.add_parser("console")
    sub.add_parser("stop")
    root_parser = sub.add_parser("root", help="pack the finished Void root into an archive, "
                                              "or unpack one in its place, as CI's cache does")
    root_parser.add_argument("action", choices=["save", "restore", "key"])
    root_parser.add_argument("archive", type=Path, nargs="?")
    args = parser.parse_args()
    if args.cmd == "root" and (args.archive is None) != (args.action == "key"):
        parser.error("`root save` and `root restore` take an archive, and `root key` takes none")
    if args.cmd == "build":
        image.build(args.force, args.lab_account, args.murmuration_pair, args.murmuration_record,
                    args.without_murmuration)
    elif args.cmd in ("boot", "check", "stop"):
        with guest_lock():
            if args.cmd == "boot":
                boot(window=args.window, persistent=args.persistent)
            elif args.cmd == "stop":
                stop()
            else:
                if running():
                    raise SystemExit("The guest is already running; `void_base.py stop` first")
                check(args.murmuration_pair, args.murmuration_record, args.without_murmuration)
    elif args.cmd == "ssh":
        if not running():
            raise SystemExit("The guest is not running")
        user = desktop_account() if args.person else "root"
        os.execvp("ssh", ssh_args(user) + ([" ".join(args.command)] if args.command else []))
    elif args.cmd == "console":
        if not shutil.which("socat"):
            raise SystemExit("The console needs socat (package socat)")
        os.execvp("socat", ["socat", "-,raw,echo=0,escape=0x1d", f"UNIX-CONNECT:{SERIAL_SOCK}"])
    elif args.cmd == "root" and args.action == "key":
        print(rootfs.root_key())
    elif args.cmd == "root":
        rootfs.save_root(args.archive) if args.action == "save" else rootfs.restore_root(args.archive)


if __name__ == "__main__":
    main()
