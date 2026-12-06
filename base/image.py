"""Desktop compilation, person account validation, and UEFI disk image assembly."""
import datetime
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

import rootfs

BUILD_ROOT = rootfs.WORK / "buildroot"
TARGET = rootfs.WORK / "target"
BASE_DISK = rootfs.WORK / "base.raw"
KEY = rootfs.WORK / "id_ed25519"
# The person's account: its name and password hash, kept outside git. See
# README.md, "The person's account".
ACCOUNT_FILE = rootfs.HERE / "account.json"

# What the desktop is built from: each Cargo project, and the part of the
# target directory it builds in. The apps share theirs.
PROJECTS = [
    ("compositor", "compositor"), ("apps/shell", ""), ("apps/files", ""),
    ("apps/editor", ""), ("apps/monitor", ""), ("apps/viewer", ""),
    ("apps/calc", ""), ("apps/software", ""), ("apps/theme-studio", ""), ("libs/crowbar-calc", ""),
    ("apps/studio-settings", ""), ("apps/lever-settings", ""), ("base/helpers", "helpers"), ("lever", "lever"),
    ("base/portal", "portal"),
    ("base/notify", "notify"),
    ("libs/crowbar-actions", "actions"),
]
# The programs the image holds, and the project each comes from. The probe is
# Fulcrum's test client. The helpers are the desktop's four helpers in one
# program; see helpers/README.md.
PROGRAMS = {
    "crowbar-compositor": "compositor", "crowbar-probe": "compositor",
    "crowbaros-shell": "apps/shell", "crowbaros-files": "apps/files",
    "crowbaros-editor": "apps/editor", "crowbaros-monitor": "apps/monitor",
    "crowbaros-viewer": "apps/viewer", "crowbaros-calc": "apps/calc",
    "crowbaros-software": "apps/software",
    "crowbaros-theme-studio": "apps/theme-studio",
    "crowbaros-studio-settings": "apps/studio-settings",
    "crowbaros-lever-settings": "apps/lever-settings",
    "crowbar-helpers": "base/helpers", "crowbar-lever": "lever",
    "crowbar-agent": "lever",
    "crowbar-portal": "base/portal",
    "crowbar-notify": "base/notify",
    "crowbar-install": "libs/crowbar-actions",
    "crowbar": "libs/crowbar-actions",
}

# What the host needs, as (command or file, the Arch package that provides it).
NEEDS = [
    ("unshare", "util-linux"), ("newuidmap", "shadow"), ("curl", "curl"),
    ("mkfs.btrfs", "btrfs-progs"), ("mkfs.vfat", "dosfstools"), ("sfdisk", "util-linux"),
    ("qemu-system-x86_64", "qemu-base or qemu-desktop"), ("ssh", "openssh"),
    ("ssh-keygen", "openssh"),
]
# What building the desktop needs besides: Cargo fetches its crates on the
# host, and GPUI's preparation patches its source there.
BUILD_NEEDS = [("cargo", "rustup or rust"), ("patch", "patch")]

# The account an image gets with no account file. Its password is in this
# repository, so the image is for the lab alone.
LAB_ACCOUNT = {"name": "crowbar", "full_name": "", "password_hash": "", "password": "crowbar",
               "ssh_keys": []}
# The person's account has this UID whatever its name: the unlock helper, and
# both checks, find it by UID.
PERSON_UID = 1003
ACCOUNT_NAME = re.compile(r"[a-z_][a-z0-9_-]{0,31}")
# A crypt(5) hash: `$id$`, its settings and salt, each ended by `$`, then the
# hash itself, with nothing /etc/shadow would split on.
PASSWORD_HASH = re.compile(r"\$[0-9a-z]+\$(?:[^$:\s]+\$)+[./0-9A-Za-z]{20,}")
# One OpenSSH public key, as a `.pub` file holds it: its type, the key in
# base64, and an optional comment, on one line. No options before the type, so
# a key file cannot give a key a forced command or anything else.
SSH_PUBLIC_KEY = re.compile(r"(?:ssh-(?:ed25519|rsa)|ecdsa-sha2-nistp(?:256|384|521)"
                            r"|sk-(?:ssh-ed25519|ecdsa-sha2-nistp256)@openssh\.com)"
                            r" [A-Za-z0-9+/]+={0,2}(?: [^\n\r]*)?")


def preflight(vm=False, build=False):
    needs = NEEDS + (BUILD_NEEDS if build else [])
    missing = [f"{tool} (package {pkg})" for tool, pkg in needs if not shutil.which(tool)]
    if vm:
        missing += [f"{path} (package edk2-ovmf)"
                    for path in (rootfs.CFG["firmware_code"], rootfs.CFG["firmware_vars"])
                    if not Path(path).exists()]
        if not os.access("/dev/kvm", os.R_OK | os.W_OK):
            missing.append("read and write access to /dev/kvm (is KVM on, and are you in the kvm group?)")
        if shutil.which("qemu-system-x86_64") and '"virtio-gpu-pci"' not in subprocess.run(
                ["qemu-system-x86_64", "-device", "help"], text=True, capture_output=True).stdout:
            missing.append("QEMU's virtio-gpu-pci device (package qemu-hw-display-virtio-gpu-pci, "
                           "or set QEMU_MODULE_DIR to a directory that holds it)")
    if missing:
        raise SystemExit("This host is missing:\n  " + "\n  ".join(missing))


def opencode():
    """Where the pinned OpenCode binary is unpacked (ADR 0036)."""
    return rootfs.pinned("opencode", rootfs.CFG["opencode_url"], rootfs.CFG["opencode_sha256"],
                         "opencode") / "opencode"


def appimage_runtime():
    """Where the pinned AppImage runtime is kept. Only the lab's image holds
    it: its boot check makes a small AppImage with it, to run as the person
    through FUSE. Each AppImage brings its own runtime, so Base ships none."""
    return rootfs.pinned_file(rootfs.CFG["appimage_runtime_url"], rootfs.CFG["appimage_runtime_sha256"])


def binaries():
    """The desktop's programs, and where the build leaves each."""
    parts = dict(PROJECTS)
    return {name: TARGET / parts[project] / "release" / name for name, project in PROGRAMS.items()}


def rust_toolchain():
    """Where the Rust that builds the desktop is installed: Rust's own release
    at `rust_url`, checked against its pin. Void's `rust` package can trail
    the Rust that GPUI needs, so the build root takes this one and links with
    Void's gcc. It is installed once for each pin, beside the archive.

    Only the archive and the installed toolchain are kept. Each install
    unpacks the archive in a directory of its own and removes it after, so
    builds that share the cache never remove what another is reading."""
    name = rootfs.CFG["rust_url"].rsplit("/", 1)[1].removesuffix(".tar.xz")
    toolchain = rootfs.CACHE / f"rust-{rootfs.CFG['rust_sha256']}-toolchain"
    # Whole: cargo, rustc, and the standard library they build against.
    parts = ("bin/cargo", "bin/rustc", "lib/rustlib/x86_64-unknown-linux-gnu/lib")
    whole = lambda: all((toolchain / part).exists() for part in parts)
    if whole():
        return toolchain
    archive = rootfs.pinned_file(rootfs.CFG["rust_url"], rootfs.CFG["rust_sha256"])
    with tempfile.TemporaryDirectory(prefix=toolchain.name + ".unpacked.", dir=rootfs.CACHE) as unpacked:
        with tarfile.open(archive) as tar:
            tar.extractall(unpacked, filter="data")
        # Installed beside its place and moved there whole, so an install that
        # stops partway is never taken for the toolchain.
        installing = Path(tempfile.mkdtemp(prefix=toolchain.name + ".", dir=rootfs.CACHE))
        try:
            installing.chmod(0o755)
            rootfs.run("bash", Path(unpacked) / name / "install.sh", f"--prefix={installing}",
                       "--components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu",
                       "--disable-ldconfig")
            try:
                installing.rename(toolchain)
            except OSError:
                # Another build installed the same pin first, or a toolchain
                # was left without one of its parts, as a cache restored in
                # part leaves it. That one is made again. Two builds repairing
                # the same half-made toolchain at once could still remove the
                # other's; that needs both a damaged cache and two builds, and
                # is not guarded against.
                if not whole():
                    shutil.rmtree(toolchain, ignore_errors=True)
                    try:
                        installing.rename(toolchain)
                    except OSError:
                        if not whole():
                            raise
        finally:
            shutil.rmtree(installing, ignore_errors=True)
    return toolchain


def compile_desktop(force):
    """Build the desktop in the Void build root, against Void's libraries,
    with the pinned Rust bound in.

    The host's Cargo registry and git checkouts are bound in, so the build runs
    offline from the crates the lockfiles name. The build root and the target
    directory are kept, so the next build starts from them."""
    rootfs.install(BUILD_ROOT, rootfs.CFG["build_packages"], "Void build root", force,
                   missing=lambda: None if (BUILD_ROOT / "usr/bin/gcc").exists() else "no gcc")
    toolchain = rust_toolchain()
    rootfs.run(sys.executable, rootfs.ROOT / "apps/shell/packaging/prepare-gpui.py")
    for project, _ in PROJECTS:
        rootfs.run("cargo", "fetch", "--locked", "--target", "x86_64-unknown-linux-gnu",
                   "--manifest-path", rootfs.ROOT / project / "Cargo.toml")
    TARGET.mkdir(parents=True, exist_ok=True)
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    # The build binds both in. Cargo makes `git` only for a git dependency.
    for cache in ("registry", "git"):
        (cargo_home / cache).mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, B=str(BUILD_ROOT), SRC=str(rootfs.ROOT), TARGET=str(TARGET), RUST=str(toolchain),
               PROJECTS=" ".join(f"{project}:{part}" for project, part in PROJECTS),
               CARGO_REGISTRY=str(cargo_home / "registry"), CARGO_GIT=str(cargo_home / "git"))
    rootfs.run(*rootfs.userns(), "--mount", "sh", rootfs.HERE / "host/build.sh", env=env)
    for name, path in binaries().items():
        print(f"{name}: sha256 {rootfs.sha256(path)}")


def warn_lab_account(why):
    bar = "!" * 78
    print(f"\n{bar}\nWARNING: {why}, so this image has the lab account `{LAB_ACCOUNT['name']}`.\n"
          f"Its password, `{LAB_ACCOUNT['password']}`, is published in this repository, so anyone "
          "at the\nmachine can unlock its desktop. Never put it on a machine anyone else can "
          "reach.\nTo set your own account, see base/README.md, \"The person's account\".\n"
          + bar + "\n", file=sys.stderr, flush=True)


def person_account(lab=False):
    """The person's account, as `image.sh` takes it: its name, full name, and
    either the password hash from the account file or the lab's password, and
    the SSH public keys the file lists. The build's own key is added in
    `image.sh`, for this account as for root.

    With `lab`, or with no account file, it is the lab account, which always
    comes with a loud warning: anyone who reads this repository knows its
    password, and the checks write the same image file a person would."""
    if lab:
        warn_lab_account("--lab-account ignores any account file, as the checks do")
        return dict(LAB_ACCOUNT)
    if not ACCOUNT_FILE.exists():
        warn_lab_account(f"there is no account file at {ACCOUNT_FILE}")
        return dict(LAB_ACCOUNT)
    try:
        account = json.loads(ACCOUNT_FILE.read_text())
    except ValueError as error:
        raise SystemExit(f"{ACCOUNT_FILE} is not JSON: {error}")
    if not isinstance(account, dict) or not {"name", "password_hash"} <= set(account) \
            or not set(account) <= {"name", "password_hash", "full_name", "ssh_keys"}:
        raise SystemExit(f"{ACCOUNT_FILE} must hold `name` and `password_hash`, and may hold "
                         "`full_name` and `ssh_keys`, and nothing else")
    name, hashed, full = account["name"], account["password_hash"], account.get("full_name", "")
    if not (isinstance(name, str) and ACCOUNT_NAME.fullmatch(name)) or name.startswith("crowbar-"):
        raise SystemExit(f"{ACCOUNT_FILE}: `name` must be a lowercase account name of up to 32 "
                         "characters, and not a crowbar- service account")
    if not (isinstance(hashed, str) and PASSWORD_HASH.fullmatch(hashed)):
        raise SystemExit(f"{ACCOUNT_FILE}: `password_hash` must be a whole crypt hash, as "
                         "`openssl passwd -6` prints it")
    if not isinstance(full, str) or any(c in full for c in ":,\n"):
        raise SystemExit(f"{ACCOUNT_FILE}: `full_name` must be text with no colon, comma, or "
                         "line break")
    keys = account.get("ssh_keys", [])
    if not (isinstance(keys, list) and all(isinstance(key, str) and SSH_PUBLIC_KEY.fullmatch(key)
                                           for key in keys)):
        raise SystemExit(f"{ACCOUNT_FILE}: `ssh_keys` must be a list of SSH public keys, each "
                         "one line as its .pub file holds it")
    return {"name": name, "full_name": full, "password_hash": hashed, "password": "",
            "ssh_keys": keys}


def names_in_root(root):
    """Every user and group name the root already has, which the person's
    account must not take."""
    names = set()
    for table in ("etc/passwd", "etc/group"):
        try:
            names |= {line.split(":", 1)[0] for line in (root / table).read_text().splitlines()}
        except FileNotFoundError:
            pass
    return names


def lab_build():
    """The mark a lab image carries of the build it is: the commit and whether
    the checkout had changes, when it was built, and each program's digest.
    A run on real hardware names it, and checks the programs against it."""
    def git(*args):
        return subprocess.run(["git", *args], cwd=rootfs.ROOT, capture_output=True, text=True).stdout
    return {"commit": git("rev-parse", "HEAD").strip(), "dirty": bool(git("status", "--porcelain")),
            "built": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "programs": {name: rootfs.sha256(path) for name, path in binaries().items()}}


def build(force=False, lab_account=False):
    preflight(build=True)
    account = person_account(lab_account)
    rootfs.rootfs(force)
    # `netdev` and `bluetooth` are groups the image makes or ensures for hardware access.
    if account["name"] in names_in_root(rootfs.ROOTFS) | {"netdev", "bluetooth"}:
        raise SystemExit(f"{ACCOUNT_FILE}: the image already has a user or group named "
                         f"`{account['name']}`; choose another name")
    if not account["password"]:
        print(f"Building with the account `{account['name']}` from {ACCOUNT_FILE}")
    compile_desktop(force)
    # Checked on every build, not only after an install: the image is never
    # written from a root that cannot drive NVIDIA's GPUs.
    if lack := rootfs.missing_from_root(rootfs.ROOTFS):
        raise SystemExit(f"The Void root at {rootfs.ROOTFS} has {lack}. Install it again with "
                         "`base/void_base.py build --force`")
    # What only the lab's image gets: python3, as the lab's checks drive the
    # guest with `python3 -c`. It comes from the root's own package index, so
    # it matches what the root was installed with.
    lab_packages = rootfs.CFG["lab_packages"] if lab_account else []
    stub_model = str(rootfs.ROOT / "lab/void/stub_model.py") if lab_account else ""
    runtime = str(appimage_runtime()) if lab_account else ""
    mark = json.dumps(lab_build()) if lab_account else ""
    xbps = rootfs.fetch() if lab_packages else None
    opencode_bin = opencode()
    if not KEY.exists():
        rootfs.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "crowbaros-base", "-f", KEY)
    # The image is written beside its place and moved there only when it is
    # whole, so a build that stops partway leaves the last whole image, or
    # none, where `boot` and a person's `dd` look for one.
    part = BASE_DISK.with_name(BASE_DISK.name + ".part")
    part.unlink(missing_ok=True)
    env = dict(os.environ, ROOTFS=str(rootfs.ROOTFS), WORK=str(rootfs.WORK), OUT=str(part),
               PUBKEY=str(KEY) + ".pub", HOSTNAME=rootfs.CFG["hostname"],
               ROOT_LABEL=rootfs.CFG["root_label"], ESP_LABEL=rootfs.CFG["esp_label"],
               ESP_MIB=str(rootfs.CFG["esp_mib"]), ROOT_GIB=str(rootfs.CFG["root_gib"]),
               KVER=rootfs.image_kernel(rootfs.ROOTFS), KERNEL_ARGS=" ".join(rootfs.CFG["kernel_args"]),
               NVIDIA_OPTIONS=" ".join(rootfs.CFG["nvidia_options"]),
               DESKTOP=str(rootfs.HERE / "desktop"), REPO_ROOT=str(rootfs.ROOT),
               OPENCODE=str(opencode_bin), STUB_MODEL=stub_model, APPIMAGE_RUNTIME=runtime, LAB_BUILD=mark,
               PERSON_UID=str(PERSON_UID),
               PERSON=account["name"], PERSON_FULL_NAME=account["full_name"],
               PERSON_PASSWORD_HASH=account["password_hash"], PERSON_PASSWORD=account["password"],
               PERSON_SSH_KEYS="".join(key + "\n" for key in account["ssh_keys"]),
               LAB_PACKAGES=" ".join(lab_packages), XBPS=str(xbps / "usr/bin") if xbps else "",
               REPOS=rootfs.CFG["void_repository"], PKGCACHE=str(rootfs.CACHE / "packages"))
    rootfs.run(*rootfs.userns(), "--mount", "sh", rootfs.HERE / "host/image.sh",
               *binaries().values(), env=env)
    part.replace(BASE_DISK)
    print(f"Built {BASE_DISK} with kernel {env['KVER']}")
    lab = " (the lab account; see the warning above)" if account["password"] else ""
    print(f"The image's person's account is `{account['name']}`{lab}.")
