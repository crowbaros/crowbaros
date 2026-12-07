"""Void Linux rootfs installation, verification, caching, and cache key.

Everything that decides what a finished Void root holds and how its archive is
packed lives in this module (along with the small subprocess and pinning
helpers it relies on). `root_key()` hashes this file, `host/rootfs.sh`, and
`ROOT_CONFIG_KEYS` from `config.json`, so edits to `image.py`, `vm.py`, or
`boot_checks.py` never invalidate CI's cached Void root.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
CFG = json.loads((HERE / "config.json").read_text())
CACHE = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "crowbaros/void"
WORK = ROOT / ".lab/base"
ROOTFS = WORK / "rootfs"

# The keys of config.json that decide the installed Void root.
ROOT_CONFIG_KEYS = ("packages", "void_repository", "xbps_static_url", "xbps_static_sha256")

# NVIDIA's kernel modules, which DKMS builds for the image's kernel while the
# root is installed. The compositor needs the first three.
NVIDIA_MODULES = ("nvidia", "nvidia-modeset", "nvidia-drm", "nvidia-uvm")

# The CPU microcode the initramfs loads before the kernel starts, one file for
# each vendor, from `intel-ucode` and `linux-firmware-amd`.
MICROCODE = ("kernel/x86/microcode/GenuineIntel.bin", "kernel/x86/microcode/AuthenticAMD.bin")

# How the root is packed into one archive and unpacked again: inside the user
# namespace the install ran in, so each file keeps its owner and group, with
# its extended attributes, ACLs, and holes. The root comes before its `.done`,
# so an unpack that stops partway leaves a root `install` does not trust.
ROOT_ARCHIVE = ["--zstd", "--numeric-owner", "--xattrs", "--xattrs-include=*", "--acls", "--sparse"]


def run(*args, **kwargs):
    print("+", shlex.join(str(a) for a in args), flush=True)
    return subprocess.run([str(a) for a in args], check=True, text=True, **kwargs)


def run_shown(*args, log, env):
    """Run a command, showing its output as it comes and keeping a copy in `log`."""
    print("+", shlex.join(str(a) for a in args), flush=True)
    with log.open("wb") as out:
        proc = subprocess.Popen([str(a) for a in args], env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT)
        while chunk := proc.stdout.read1(65536):
            out.write(chunk)
            sys.stdout.buffer.write(chunk)
            sys.stdout.buffer.flush()
        return proc.wait()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def subordinate(path):
    """The first range of IDs /etc/subuid or /etc/subgid gives the current user."""
    names = {str(os.getuid()), os.environ.get("USER", "")}
    try:
        for line in Path(path).read_text().splitlines():
            name, start, count = line.strip().split(":")
            if name in names:
                return int(start), int(count)
    except (FileNotFoundError, ValueError):
        pass
    return None


def userns():
    """`unshare` as fake root, with the user's subordinate IDs mapped from 1 up,
    so packages can give files to their own users and groups (tty, _dhcpcd)."""
    uids, gids = subordinate("/etc/subuid"), subordinate("/etc/subgid")
    if not (uids and gids):
        print("warning: no subordinate IDs in /etc/subuid and /etc/subgid; files that "
              "belong to a group other than root will belong to root", file=sys.stderr)
        return ["unshare", "-r"]
    return ["unshare", "--map-root-user", f"--map-users=1:{uids[0]}:{uids[1]}",
            f"--map-groups=1:{gids[0]}:{gids[1]}"]


def pinned_file(url, pin):
    """Where the file at `url` is kept in the cache, downloaded once for its
    pin, its SHA-256. A file that does not match the pin is refused, and one
    in the cache that does not is removed."""
    CACHE.mkdir(parents=True, exist_ok=True)
    kept = CACHE / f"{pin}-{url.rsplit('/', 1)[1]}"
    if not kept.exists():
        # Downloaded to a file of this build's own, checked there, and moved
        # into place: two builds never write one file, and a download that is
        # not the pinned file is never kept.
        handle, part = tempfile.mkstemp(prefix=kept.name + ".", dir=CACHE)
        os.close(handle)
        part = Path(part)
        try:
            run("curl", "-fL", "--retry", "3", "-o", part, url)
            if sha256(part) != pin:
                raise SystemExit(f"{url} did not match the pinned SHA-256; the download was refused")
            part.replace(kept)
        finally:
            part.unlink(missing_ok=True)
    if sha256(kept) != pin:
        kept.unlink(missing_ok=True)
        raise SystemExit(f"{kept} did not match the pinned SHA-256; it was removed")
    return kept


def pinned(name, url, pin, holds):
    """Where the archive at `url` is unpacked, which holds the file `holds`.
    Downloads and unpacks it once for each pin, its SHA-256, and refuses an
    archive that does not match the pin."""
    CACHE.mkdir(parents=True, exist_ok=True)
    # The archive and what is unpacked from it are both kept under the pin's
    # name. A new pin never finds the last one's, and a build in another
    # checkout, with another pin, leaves this one's as it is.
    target = CACHE / f"{name}-{pin}"
    witness = target / holds
    if witness.exists():
        return target
    tarball = pinned_file(url, pin)
    # Unpacked beside its place and moved there whole, so an unpacking that
    # stops partway is never taken for the archive's contents.
    unpacking = Path(tempfile.mkdtemp(prefix=target.name + ".", dir=CACHE))
    try:
        with tarfile.open(tarball) as archive:
            archive.extractall(unpacking, filter="data")
        unpacking.chmod(0o755)
        try:
            unpacking.rename(target)
        except OSError:
            # Another build unpacked the same pin first, or the directory is
            # there without the file, as a cache restored in part leaves it.
            if not witness.exists():
                shutil.rmtree(target, ignore_errors=True)
                unpacking.rename(target)
    finally:
        shutil.rmtree(unpacking, ignore_errors=True)
    return target


def fetch():
    """Where the pinned static xbps is unpacked."""
    return pinned("xbps-static", CFG["xbps_static_url"], CFG["xbps_static_sha256"],
                  "usr/bin/xbps-install.static")


def repositories():
    """Void's main repository and its nonfree repository (for NVIDIA's driver)."""
    repo = CFG["void_repository"]
    return repo, repo + "/nonfree"


def invalidate_lab_root():
    """Remove any cached lab-layered rootfs when the underlying Void root changes."""
    lab_root = WORK / "rootfs-lab"
    lab_done = WORK / "rootfs-lab.done"
    lab_part = WORK / "rootfs-lab.part"
    if lab_root.exists() or lab_part.exists() or lab_done.exists():
        run(*userns(), "rm", "-rf", lab_root, lab_part, lab_done)


def install(target, packages, what, force, missing=lambda: None, repositories=None):
    """Install a Void root of these packages, from these repositories, at `target`.

    A root counts as installed only once an install of these packages from
    these repositories finished, and `missing` names nothing the root lacks. A
    root left by a failed or interrupted install, or one built from other
    packages, is installed again."""
    if repositories is None:
        repositories = (CFG["void_repository"],)
    wanted = json.dumps({"repositories": list(repositories), "packages": packages})
    done = target.with_name(target.name + ".done")
    if not force and target.exists() and done.exists() and done.read_text() == wanted:
        print(f"Using the {what} at {target} (pass --force to install it again)")
        return
    if target.exists() and not force:
        print(f"The {what} at {target} is not a finished install of these packages; "
              "installing it again")
    xbps = fetch()
    WORK.mkdir(parents=True, exist_ok=True)
    done.unlink(missing_ok=True)
    if target == ROOTFS:
        invalidate_lab_root()
    env = dict(os.environ, XBPS=str(xbps / "usr/bin"), ROOTFS=str(target),
               REPOS=" ".join(repositories), KEYS=str(xbps / "var/db/xbps/keys"),
               PKGCACHE=str(CACHE / "packages"), PACKAGES=" ".join(packages))
    log = target.with_name(target.name + ".log")
    print(f"Installing the {what}: {len(packages)} packages and what they depend on. The first "
          f"time, this downloads them into {CACHE / 'packages'}.", flush=True)
    # In a mount namespace of its own, so the root can borrow the host's /dev.
    if run_shown(*userns(), "--mount", "sh", HERE / "host/rootfs.sh", log=log, env=env) != 0:
        raise SystemExit(f"Installing the {what} failed; the output is in {log}")
    if lack := missing():
        raise SystemExit(f"The {what} has {lack} after the install; see {log}")
    done.write_text(wanted)
    print(f"Installed the {what} at {target} (log: {log})")


def image_kernel(root):
    """The version of the kernel the image boots: the newest in /boot. The
    build checks it and hands it to host/image.sh. None if there is none."""
    def version(path):
        return [(0, int(part), "") if part.isdigit() else (1, 0, part)
                for part in re.split(r"(\d+)", path.name.removeprefix("vmlinuz-")) if part]
    kernels = sorted((root / "boot").glob("vmlinuz-*"), key=version)
    return kernels[-1].name.removeprefix("vmlinuz-") if kernels else None


def early_cpio(image):
    """The names in the uncompressed cpio archive at the start of an
    initramfs, where dracut puts the microcode the kernel loads first. Empty
    when the initramfs has no such archive."""
    names, offset = [], 0
    while image[offset:offset + 6] == b"070701":
        header = image[offset:offset + 110]
        filesize, namesize = int(header[54:62], 16), int(header[94:102], 16)
        name = image[offset + 110:offset + 110 + namesize - 1].decode(errors="replace")
        if name == "TRAILER!!!":
            break
        names.append(name)
        data = (offset + 110 + namesize + 3) & ~3
        offset = (data + filesize + 3) & ~3
    return names


def missing_from_root(root):
    """What the root lacks to boot the image, or None: the kernel, NVIDIA's
    modules for it, and both vendors' microcode in its initramfs. xbps reports
    success when DKMS fails to build the modules, and when the initramfs was
    made before the microcode was installed, so the root itself is the only
    witness."""
    kernel = image_kernel(root)
    if kernel is None:
        return "no kernel in /boot"
    try:
        with (root / "boot" / f"initramfs-{kernel}.img").open("rb") as initramfs:
            early = early_cpio(initramfs.read(64 << 20))
    except FileNotFoundError:
        return f"no initramfs for kernel {kernel}"
    if lack := [path.rsplit("/", 1)[1] for path in MICROCODE if path not in early]:
        return (f"no {', '.join(lack)} microcode in the initramfs for kernel {kernel}: it was made "
                "before the microcode was installed")
    try:
        listed = (root / "usr/lib/modules" / kernel / "modules.dep").read_text()
    except FileNotFoundError:
        listed = ""
    names = {line.split(":", 1)[0].rsplit("/", 1)[-1].split(".ko", 1)[0]
             for line in listed.splitlines()}
    if lack := [name for name in NVIDIA_MODULES if name not in names]:
        return (f"no {', '.join(lack)} module for kernel {kernel}: NVIDIA's DKMS build did not "
                f"finish; see its make.log under {root}/var/lib/dkms/nvidia")
    return None


def rootfs(force):
    install(ROOTFS, CFG["packages"], "Void root", force,
            missing=lambda: missing_from_root(ROOTFS), repositories=repositories())


def save_root(archive):
    """Pack the finished Void root into `archive`. CI caches it, so a run
    whose root would be installed from the same files restores it instead."""
    done = ROOTFS.with_name(ROOTFS.name + ".done")
    if not done.exists() or (lack := missing_from_root(ROOTFS)):
        raise SystemExit(f"The Void root at {ROOTFS} is not a finished install"
                         + (f": it has {lack}" if done.exists() else "") + "; nothing saved")
    part = archive.with_name(archive.name + ".part")
    part.parent.mkdir(parents=True, exist_ok=True)
    run(*userns(), "tar", *ROOT_ARCHIVE, "-C", WORK, "-cf", part, ROOTFS.name, done.name)
    part.replace(archive)
    print(f"Saved the Void root to {archive} ({archive.stat().st_size >> 20} MiB)")


def restore_root(archive):
    """Unpack a root `save_root` packed, in place of the one here. The build
    still checks it as it checks any root: `install` uses it only if it was
    installed from the packages and repositories asked for now, and the image
    is written only from a root that has its kernel, microcode, and NVIDIA's
    modules. An archive that does not unpack leaves no root to trust, and the
    build installs one."""
    done = ROOTFS.with_name(ROOTFS.name + ".done")
    WORK.mkdir(parents=True, exist_ok=True)
    done.unlink(missing_ok=True)
    invalidate_lab_root()
    try:
        run(*userns(), "rm", "-rf", ROOTFS)
        run(*userns(), "tar", *ROOT_ARCHIVE, "-C", WORK, "-xpf", archive)
    except subprocess.CalledProcessError:
        done.unlink(missing_ok=True)
        print(f"{archive} did not unpack; the build installs the Void root", flush=True)
        return False
    print(f"Restored the Void root from {archive}")
    return True


def root_key():
    """A digest of all that decides what a finished Void root holds and how
    its archive is packed: this module (`base/rootfs.py`), the `config.json`
    keys in `ROOT_CONFIG_KEYS` (the packages, the repository, and the pinned
    xbps), and `host/rootfs.sh`. CI's cache keys the root on it, so a change
    to anything else (boot checks, image assembly, VM helpers, or CLI) still
    restores the root main installed."""
    decides = {
        "config": {key: CFG[key] for key in sorted(ROOT_CONFIG_KEYS)},
        "script": (HERE / "host/rootfs.sh").read_text(),
        "code": Path(__file__).read_text(),
    }
    return hashlib.sha256(json.dumps(decides, sort_keys=True).encode()).hexdigest()
