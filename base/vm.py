"""Shared QEMU/UEFI and SSH guest lifecycle helpers for Base and the Void lab."""
import os
from pathlib import Path
import shutil
import subprocess
import time

import rootfs


def pid_running(pidfile):
    """Whether the QEMU process named by `pidfile` is still alive."""
    try:
        os.kill(int(Path(pidfile).read_text().strip()), 0)
        return True
    except (FileNotFoundError, ProcessLookupError, ValueError):
        return False


def qemu_command(name, disk, nvram, ssh_port, cfg=None, outputs=2, persistent=False):
    """The VM an image boots in: UEFI firmware with its own variables, KVM, a
    virtio disk and network with SSH forwarded, and for the desktop a virtio
    GPU with `outputs` connectors (past the first, each starts unplugged), a
    keyboard, and a tablet. There is no VGA card: it would be a second DRM
    device, and the primary one. Add the serial port, a control socket, and a
    display."""
    cfg = rootfs.CFG if cfg is None else cfg
    cache = "writeback" if persistent else "unsafe"
    return [
        "qemu-system-x86_64", "-name", name,
        "-machine", "q35,accel=kvm", "-cpu", "host",
        "-m", str(cfg["memory_mib"]), "-smp", str(cfg["vcpus"]),
        "-drive", f"if=pflash,format=raw,readonly=on,file={cfg['firmware_code']}",
        "-drive", f"if=pflash,format=raw,file={nvram}",
        "-drive", f"file={disk},format=raw,if=virtio,cache={cache}",
        "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{ssh_port}-:22",
        "-device", "virtio-net-pci,netdev=n0",
        "-vga", "none", "-device", f"virtio-gpu-pci,id=gpu0,max_outputs={outputs},xres=1280,yres=960",
        "-device", "virtio-keyboard-pci", "-device", "virtio-tablet-pci",
    ]


def prepare_disk(base_disk, disk, nvram, cfg=None, copy_fn=None):
    """Copy `base_disk` to a grown sparse copy at `disk` and copy UEFI NVRAM."""
    cfg = rootfs.CFG if cfg is None else cfg
    disk = Path(disk)
    if copy_fn is None:
        subprocess.run(["cp", "--reflink=auto", "--sparse=always", base_disk, disk], check=True)
    else:
        copy_fn("cp", "--reflink=auto", "--sparse=always", base_disk, disk)
    # Larger than the image, as a person's disk is, so the root grows on boot.
    os.truncate(disk, max(disk.stat().st_size, cfg["disk_gib"] << 30))
    shutil.copyfile(cfg["firmware_vars"], nvram)


def ssh_control_path(sockets_dir, user="root"):
    """Short Unix socket path for OpenSSH ControlMaster multiplexing."""
    return Path(sockets_dir) / f"ssh-{user}.sock"


def ssh_args(key, ssh_port, known_hosts, user="root", control_path=None):
    """OpenSSH argv connecting to a local QEMU guest on `ssh_port`.

    When `control_path` is given and its parent directory exists, OpenSSH
    multiplexes commands over one persistent connection so checks running
    hundreds of guest commands pay the SSH handshake only once per user.
    """
    args = [
        "ssh", "-i", str(key), "-p", str(ssh_port),
        "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5",
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", f"UserKnownHostsFile={known_hosts}",
        "-o", "GlobalKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR",
    ]
    if control_path is not None and Path(control_path).parent.is_dir():
        args += [
            "-o", "ControlMaster=auto",
            "-o", f"ControlPath={control_path}",
            "-o", "ControlPersist=60",
            "-o", "ServerAliveInterval=5",
            "-o", "ServerAliveCountMax=2",
        ]
    args.append(f"{user}@127.0.0.1")
    return args


def close_ssh_controls(sockets_dir):
    """Tear down any lingering OpenSSH ControlMaster sockets in `sockets_dir`."""
    directory = Path(sockets_dir)
    if not directory.is_dir():
        return
    for sock in directory.glob("ssh-*.sock"):
        try:
            subprocess.run(
                ["ssh", "-o", f"ControlPath={sock}", "-O", "exit", "127.0.0.1"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5,
            )
        except (OSError, subprocess.TimeoutExpired):
            pass
        sock.unlink(missing_ok=True)


def ssh_run(key, ssh_port, known_hosts, command, user="root", timeout=60, control_path=None):
    """Run one command in the guest over SSH and return CompletedProcess."""
    return subprocess.run(
        ssh_args(key, ssh_port, known_hosts, user, control_path=control_path) + [command],
        text=True, capture_output=True, timeout=timeout,
    )


def wait_for(predicate, running_fn, timeout, what, serial_log, interval=0.5):
    """Poll `predicate()` until true, raising RuntimeError if QEMU exits or times out."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        if not running_fn():
            raise RuntimeError(f"QEMU exited while waiting for {what}; see {serial_log}")
        time.sleep(interval)
    raise RuntimeError(f"Timed out after {timeout}s waiting for {what}; see {serial_log}")


def stop_guest(pidfile, running_fn, poweroff_fn, fallback_quit, grace_steps=100, fallback_steps=50,
               interval=0.2, sleep_fn=None):
    """Gracefully power off a guest, falling back to `fallback_quit(pid)`.

    Returns `None` if no guest was running, `(pid, True)` once it has exited,
    or `(pid, False)` if it is still alive after the fallback deadline. If
    `poweroff_fn()` returns `False`, the graceful wait is skipped immediately.
    Only unlinks `pidfile` once the process is actually gone so a runaway guest
    is still recognized as running.
    """
    pidfile = Path(pidfile)
    if not running_fn():
        return None
    if sleep_fn is None:
        sleep_fn = time.sleep
    pid = int(pidfile.read_text().strip())
    try:
        if poweroff_fn() is not False:
            for _ in range(grace_steps):
                if not running_fn():
                    pidfile.unlink(missing_ok=True)
                    return (pid, True)
                sleep_fn(interval)
            if not running_fn():
                pidfile.unlink(missing_ok=True)
                return (pid, True)
    except (OSError, subprocess.TimeoutExpired):
        pass
    fallback_quit(pid)
    for _ in range(fallback_steps):
        if not running_fn():
            pidfile.unlink(missing_ok=True)
            return (pid, True)
        sleep_fn(interval)
    if not running_fn():
        pidfile.unlink(missing_ok=True)
        return (pid, True)
    return (pid, False)
