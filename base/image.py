"""Desktop compilation, person account validation, and UEFI disk image assembly."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

import capacity
import murmuration
import rootfs

BUILD_ROOT = rootfs.WORK / "buildroot"
TARGET = rootfs.WORK / "target"
BASE_DISK = rootfs.WORK / "base.raw"
KEY = rootfs.WORK / "id_ed25519"
# Account name and password hash kept outside git; see base/README.md ("The person's account").
ACCOUNT_FILE = rootfs.HERE / "account.json"

# Fulcrum keeps its own Cargo project, lockfile, and target dir; every other program is built from
# the root Cargo workspace.
COMPOSITOR_PROJECT = "compositor"
PROGRAMS = {
    "crowbar-compositor": "compositor", "crowbar-probe": "compositor/probe",
    "crowbaros-shell": "apps/shell", "crowbaros-files": "apps/files",
    "crowbaros-editor": "apps/editor", "crowbaros-monitor": "apps/monitor",
    "crowbaros-viewer": "apps/viewer", "crowbaros-calc": "apps/calc",
    "crowbaros-software": "apps/software",
    "crowbaros-theme-studio": "apps/theme-studio",
    "crowbaros-transfer": "apps/transfer",
    "crowbaros-studio-settings": "apps/studio-settings",
    "crowbaros-lever-settings": "apps/lever-settings",
    "crowbar-helpers": "base/helpers", "crowbar-launcher": "base/launcher",
    "crowbar-identity": "base/identity",
    "crowbar-lever": "lever", "crowbar-tree-driver": "lever",
    "crowbar-agent": "lever/client", "crowbar-remote": "lever/remote",
    "crowbar-portal": "base/portal",
    "crowbar-notify": "base/notify",
    "crowbar": "libs/crowbar-actions/cli",
    "crowbar-transfer": "base/transfer",
    "crowbar-recorder": "base/recorder",
    "crowbar-vendor-updates": "base/vendor-updates",
    "crowbar-zone-suggestions": "base/zone-suggestions",
}
LAB_PROGRAMS = ("crowbar-probe", "crowbar-tree-driver")

NEEDS = [
    ("unshare", "util-linux"), ("newuidmap", "shadow"), ("curl", "curl"),
    ("mkfs.btrfs", "btrfs-progs"), ("mkfs.vfat", "dosfstools"), ("sfdisk", "util-linux"),
    ("qemu-system-x86_64", "qemu-base or qemu-desktop"), ("ssh", "openssh"),
    ("ssh-keygen", "openssh"),
]
# Host-side build tools: Cargo fetches crates and GPUI preparation patches source before entering chroot.
BUILD_NEEDS = [("cargo", "rustup or rust"), ("patch", "patch")]

LAB_ACCOUNT = {"name": "crowbar", "full_name": "", "password_hash": "", "password": "crowbar",
               "ssh_keys": []}
# Fixed UID whatever the account name; desktop services and helpers match the person by UID.
PERSON_UID = 1003
ACCOUNT_NAME = re.compile(r"[a-z_][a-z0-9_-]{0,31}")
# crypt(5) hash format; excludes ':' and whitespace so /etc/shadow fields do not split.
PASSWORD_HASH = re.compile(r"\$[0-9a-z]+\$(?:[^$:\s]+\$)+[./0-9A-Za-z]{20,}")
# Single-line OpenSSH .pub key without leading options so keys cannot inject authorized_keys commands.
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
    """Where the pinned OpenCode binary is unpacked."""
    return rootfs.pinned("opencode", rootfs.CFG["opencode_url"], rootfs.CFG["opencode_sha256"],
                         "opencode") / "opencode"


def opencode_license():
    """Where OpenCode's license at the pinned tag is kept. Its release archive
    holds only the binary, so Base ships the license beside it."""
    return rootfs.pinned_file(rootfs.CFG["opencode_license_url"], rootfs.CFG["opencode_license_sha256"])


def spelling_files():
    revision = rootfs.CFG["spelling_revision"]
    source = f"https://raw.githubusercontent.com/LibreOffice/dictionaries/{revision}/en"
    checks = rootfs.HERE / "desktop/spelling/SHA256SUMS"
    pins = {name: digest for digest, name in (line.split() for line in checks.read_text().splitlines())}
    files = {"SPELLING_AFF": "en_US.aff", "SPELLING_DIC": "en_US.dic", "SPELLING_NOTICE": "README_en_US.txt"}
    return {key: str(rootfs.pinned_file(f"{source}/{name}", pins[name])) for key, name in files.items()}


def void_apps():
    """Where the pinned names and icons of Void's apps are unpacked, with the
    icons' licences and sources."""
    names = rootfs.pinned("void-apps", rootfs.CFG["void_apps_url"], rootfs.CFG["void_apps_sha256"], "apps.json")
    check_catalog_pictures(names)
    return names


def check_catalog_pictures(names, recipes=rootfs.ROOT / "libs/crowbar-actions/recipes"):
    """Refuses names in which an app of the catalog that takes its picture from
    its Void package would get none, or that of another launcher entry."""
    rows = json.loads((names / "apps.json").read_text(encoding="utf-8"))["apps"]
    for recipe in sorted(recipes.glob("*.toml")):
        void = tomllib.loads(recipe.read_text(encoding="utf-8")).get("void", {})
        if "entry" not in void or any(recipe.with_suffix(kind).is_file() for kind in (".svg", ".png")):
            continue
        package = void["packages"][0]
        picture = f"{package}.png"
        shown = [(row["package"], row["entry"]) for row in rows if row["icon"] == picture]
        if shown != [(package, void["entry"])] or not (names / "icons" / picture).is_file():
            raise SystemExit(f"{recipe.stem}'s picture in the pinned names of Void's apps is not that of "
                             f"{void['entry']}: {picture} is of {shown or 'no app'}")


def appimage_runtime():
    """Where the pinned AppImage runtime is kept. Only the lab's image holds
    it: its boot check makes a small AppImage with it, to run as the person
    through FUSE. Each AppImage brings its own runtime, so Base ships none."""
    return rootfs.pinned_file(rootfs.CFG["appimage_runtime_url"], rootfs.CFG["appimage_runtime_sha256"])


def compositor_programs():
    """The programs built from Fulcrum's own Cargo project. Each has a
    `--bin` of its own in `build.sh`."""
    return [name for name, manifest in PROGRAMS.items()
            if Path(manifest).parts[0] == COMPOSITOR_PROJECT]


def workspace_programs():
    """The programs built from the root Cargo workspace, in the order
    `build.sh` is handed them."""
    own = compositor_programs()
    return [name for name in PROGRAMS if name not in own]


def binaries():
    """Every program the build makes, and where it leaves each. The build
    makes them all whichever image it is for."""
    own = compositor_programs()
    return {name: TARGET / (COMPOSITOR_PROJECT if name in own else "") / "release" / name
            for name in PROGRAMS}


def image_binaries(lab_account):
    """The programs an image holds, and where the build leaves each: the
    desktop's, and in an image built with the lab account the lab's too
    (`LAB_PROGRAMS`). The lab's checks run Fulcrum's test client and Lever's
    tree driver inside the guest and nothing in the desktop does, so a
    person's image has neither."""
    return {name: path for name, path in binaries().items()
            if lab_account or name not in LAB_PROGRAMS}


def rust_toolchain():
    """Where the Rust that builds the desktop is installed: Rust's own release
    at `rust_url`, checked against its pin. Void's `rust` package can trail
    the Rust that GPUI needs, so the build root takes this one and links with
    Void's gcc."""
    return pinned_rust(rootfs.CFG["rust_url"], rootfs.CFG["rust_sha256"])


def pinned_rust(url, sha256):
    """Install Rust once for each pin, beside the archive.

    Only the archive and the installed toolchain are kept. Each install
    unpacks the archive in a directory of its own and removes it after, so
    builds that share the cache never remove what another is reading."""
    name = url.rsplit("/", 1)[1].removesuffix(".tar.xz")
    toolchain = rootfs.CACHE / f"rust-{sha256}-toolchain"
    parts = ("bin/cargo", "bin/rustc", "lib/rustlib/x86_64-unknown-linux-gnu/lib")

    def whole():
        return all((toolchain / part).exists() for part in parts)

    if whole():
        return toolchain
    archive = rootfs.pinned_file(url, sha256)
    with tempfile.TemporaryDirectory(prefix=toolchain.name + ".unpacked.", dir=rootfs.CACHE) as unpacked:
        with tarfile.open(archive) as tar:
            tar.extractall(unpacked, filter="data")
        # Stage install in a sibling dir and rename atomically so interrupted installs are never reused.
        installing = Path(tempfile.mkdtemp(prefix=toolchain.name + ".", dir=rootfs.CACHE))
        try:
            installing.chmod(0o755)
            rootfs.run("bash", Path(unpacked) / name / "install.sh", f"--prefix={installing}",
                       "--components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu",
                       "--disable-ldconfig")
            try:
                installing.rename(toolchain)
            except OSError:
                # Rename lost to a concurrent build or partial cache dir; replace only if incomplete (concurrent repair unguarded).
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
    rootfs.run(sys.executable, rootfs.ROOT / "third_party/gpui/packaging/prepare-gpui.py")
    for manifest in (rootfs.ROOT / "compositor/Cargo.toml", rootfs.ROOT / "Cargo.toml"):
        rootfs.run("cargo", "fetch", "--locked", "--target", "x86_64-unknown-linux-gnu",
                   "--manifest-path", manifest)
    TARGET.mkdir(parents=True, exist_ok=True)
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    # Both dirs must exist before bind-mounting in build.sh; Cargo only creates git/ for git dependencies.
    for cache in ("registry", "git"):
        (cargo_home / cache).mkdir(parents=True, exist_ok=True)
    bin_args = [arg for name in workspace_programs() for arg in ("--bin", name)]
    env = dict(os.environ, B=str(BUILD_ROOT), SRC=str(rootfs.ROOT), TARGET=str(TARGET), RUST=str(toolchain),
               CARGO_REGISTRY=str(cargo_home / "registry"), CARGO_GIT=str(cargo_home / "git"))
    rootfs.run(*capacity.command("build", *rootfs.userns(), "--mount", "sh", rootfs.HERE / "host/build.sh", *bin_args),
               env=env)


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


def fjord_release(pair, record, without_murmuration):
    if without_murmuration:
        if pair is not None or record is not None:
            raise ValueError("--without-murmuration cannot be combined with a pair or record")
        return "", ""
    if pair is not None or record is not None:
        return murmuration.prepare(pair, record)
    source = rootfs.pinned("murmuration", rootfs.CFG["murmuration_url"], rootfs.CFG["murmuration_sha256"],
                           "pair.sha256")
    expected = rootfs.CFG["murmuration_files_sha256"]
    if murmuration.verify(source) != expected:
        raise ValueError("the cached files do not match the pinned Fjord release")
    return str(source), expected


def image_file(path):
    """The line of a build's output that names the image file it made. The
    file keeps this identity when it is renamed into place."""
    info = os.stat(path, follow_symlinks=False)
    return f"Image file: device {info.st_dev}, inode {info.st_ino}, modified {info.st_mtime_ns}"


def build(force=False, lab_account=False, murmuration_pair=None, murmuration_record=None, without_murmuration=False):
    preflight(build=True)
    account = person_account(lab_account)
    try:
        pair, pair_digest = fjord_release(murmuration_pair, murmuration_record, without_murmuration)
    except (OSError, ValueError, tarfile.TarError) as error:
        raise SystemExit(f"Murmuration pair refused: {error}") from error
    rootfs.rootfs(force)
    # Reserve groups created later by image.sh alongside existing rootfs names.
    if account["name"] in names_in_root(rootfs.ROOTFS) | {"netdev", "bluetooth"}:
        raise SystemExit(f"{ACCOUNT_FILE}: the image already has a user or group named "
                         f"`{account['name']}`; choose another name")
    if not account["password"]:
        print(f"Building with the account `{account['name']}` from {ACCOUNT_FILE}")
    compile_desktop(force)
    programs = image_binaries(lab_account)
    for name, path in programs.items():
        print(f"{name}: sha256 {rootfs.sha256(path)}")
    # Re-check cached roots on every build so an incomplete root never produces an image.
    if lack := rootfs.missing_from_root(rootfs.ROOTFS):
        raise SystemExit(f"The Void root at {rootfs.ROOTFS} has {lack}. Install it again with "
                         "`base/void_base.py build --force`")
    # Lab-only packages (e.g. squashfs-tools for guest checks) come from the root's own package index.
    lab_packages = rootfs.CFG["lab_packages"] if lab_account else []
    if any(not name or "\n" in name for name in lab_packages):
        raise SystemExit("Each lab package needs a nonempty, single-line name")
    stub_model = str(rootfs.ROOT / "lab/void/stub_model.py") if lab_account else ""
    runtime = str(appimage_runtime()) if lab_account else ""
    xbps = rootfs.fetch() if lab_packages else None
    opencode_bin = opencode()
    opencode_notice = opencode_license()
    names = void_apps()
    spelling = spelling_files()
    if not KEY.exists():
        rootfs.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "crowbaros-base", "-f", KEY)
    # Stage disk image as .part and rename atomically so interrupted builds never leave a partial base.raw.
    part = BASE_DISK.with_name(BASE_DISK.name + ".part")
    part.unlink(missing_ok=True)
    env = dict(os.environ, **spelling, ROOTFS=str(rootfs.ROOTFS), WORK=str(rootfs.WORK), OUT=str(part),
               PUBKEY=str(KEY) + ".pub", HOSTNAME=rootfs.CFG["hostname"],
               ROOT_LABEL=rootfs.CFG["root_label"], ESP_LABEL=rootfs.CFG["esp_label"],
               ESP_MIB=str(rootfs.CFG["esp_mib"]), ROOT_GIB=str(rootfs.CFG["root_gib"]),
               KVER=rootfs.image_kernel(rootfs.ROOTFS), KERNEL_ARGS=" ".join(rootfs.CFG["kernel_args"]),
               NVIDIA_OPTIONS=" ".join(rootfs.CFG["nvidia_options"]),
               DESKTOP=str(rootfs.HERE / "desktop"), REPO_ROOT=str(rootfs.ROOT),
               OPENCODE=str(opencode_bin), OPENCODE_LICENSE=str(opencode_notice), VOID_APPS=str(names), STUB_MODEL=stub_model, APPIMAGE_RUNTIME=runtime,
               PERSON_UID=str(PERSON_UID),
               PERSON=account["name"], PERSON_FULL_NAME=account["full_name"],
               PERSON_PASSWORD_HASH=account["password_hash"], PERSON_PASSWORD=account["password"],
               PERSON_SSH_KEYS="".join(key + "\n" for key in account["ssh_keys"]),
               MURMURATION_PAIR=pair, MURMURATION_DIGEST=pair_digest,
               LAB_PACKAGES="\n".join(lab_packages), XBPS=str(xbps / "usr/bin") if xbps else "",
               REPOS=rootfs.CFG["void_repository"], PKGCACHE=str(rootfs.CACHE / "packages"))
    rootfs.run(*rootfs.userns(), "--mount", "sh", rootfs.HERE / "host/image.sh",
               *programs.values(), env=env)
    made = image_file(part)
    part.replace(BASE_DISK)
    print(f"Built {BASE_DISK} with kernel {env['KVER']}")
    lab = " (the lab account; see the warning above)" if account["password"] else ""
    print(f"The image's person's account is `{account['name']}`{lab}.")
    print(made)
