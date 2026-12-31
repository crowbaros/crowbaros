#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Self-hosting CrowbarOS developer bootstrap and live-apply workflow.

Builds CrowbarOS natively on a running CrowbarOS machine and applies changes
live without rebuilding a disk image. Uses only the Python standard library.

    crowbar_dev.py setup [gallery|kani] [--no-vm] [--dry-run]
    crowbar_dev.py apply [WHAT...] [--changed] [--all] [--since REF] [--dev]
                         [--test] [--no-restart] [--restart-now] [--no-snapshot]
                         [--lever-timeout SECONDS] [--include-lab] [--dry-run]
    crowbar_dev.py nested [--dev] [-- ARGS...]
    crowbar_dev.py status
    crowbar_dev.py revert [WHAT...] [--all] [--prev] [--restart-now] [--no-restart]
    crowbar_dev.py list
"""
import argparse
from collections import deque
from datetime import datetime, timezone
import getpass
import json
import os
from pathlib import Path
import pwd
import re
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import capacity
import image
import rootfs

HERE = rootfs.HERE
ROOT = rootfs.ROOT
CFG = rootfs.CFG

DEFAULT_STORE = Path("/var/lib/crowbar-dev")
DEFAULT_ROOT_HELPER_SOCKET = Path("/run/crowbar-root-helper/socket")
DEFAULT_BIN_DIR = Path("/usr/local/bin")
SNAPSHOTS_CLI = DEFAULT_BIN_DIR / "crowbar-snapshots"
SNAPSHOT_CANCELLED = 3
DEFAULT_SERVICE_DIR = Path("/var/service")
DEFAULT_LOG_DIR = Path("/var/log")

ROOT_HELPER_VERSION = 1
MAX_FRAME_BYTES = 4 * 1024 * 1024

LAYERS = ("assets", "skills", "services", "system", "spelling", "void-apps", "opencode", "packages")
RUST_DEV_COMPONENTS = ("clippy-preview", "rustfmt-preview")
KANI_BIN_LINKS = ("cargo-kani", "kani")
RUST_DEV_TOOLS = ("rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver")
RUST_BIN_LINKS = ("cargo", "rustc", "rustdoc", *RUST_DEV_TOOLS)
GALLERY_PACKAGES = ("sway", "wtype", "grim")
VM_PACKAGES = (
    "qemu-system-amd64",
    "qemu-img",
    "edk2-ovmf",
    "dosfstools",
    "socat",
    "util-linux",
    "shadow",
)

SERVICE_RESTARTS = {
    "crowbar-compositor": ("crowbar-compositor",),
    "crowbaros-shell": ("crowbar-shell",),
    "crowbar-launcher": ("crowbar-launcher", "crowbar-shell"),
    "crowbar-helpers": (
        "crowbar-unlock",
        "crowbar-ctrl-alt-del",
        "crowbar-root-helper",
        "crowbar-shell",
    ),
    "crowbar-identity": ("crowbar-identity",),
    "crowbar-lever": ("crowbar-lever",),
    "crowbar-transfer": ("crowbar-transfer",),
    "crowbar-recorder": ("crowbar-recorder",),
    "crowbar-vendor-updates": ("crowbar-vendor-updates",),
    "crowbar-zone-suggestions": ("crowbar-zone-suggestions",),
    "crowbar-notify": ("pkill:crowbar-notify",),
    "crowbar-portal": ("pkill:crowbar-portal",),
}

# Groups image.sh makes that a machine installed from an older image lacks.
SERVICE_GROUPS = ("crowbar-recorder",)
SERVICE_ACCOUNTS = ("crowbar-identity",)

DISRUPTIVE_SERVICES = frozenset(
    {"crowbar-compositor", "crowbar-launcher", "crowbar-pipewire", "crowbar-apps"}
)
DETACHED_SERVICES = frozenset({"crowbar-root-helper"})
SNAPSHOT_PROGRAMS = frozenset({"crowbar-compositor", "crowbar-launcher", "crowbar-helpers"})
SNAPSHOT_LAYERS = frozenset({"services", "system", "packages"})

THREAD_NAME_RE = re.compile(r"^[A-Za-z0-9_-]{1,255}$")
SV_STATUS_RE = re.compile(
    r"^(run|down|finish):\s+\S+:\s+(?:\(pid\s+(\d+)\)\s+)?(\d+)s"
)
OVMF_CODE_CANDIDATES = (
    "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_CODE.4m.fd",
    "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "/usr/share/OVMF/OVMF_CODE.fd",
    "/usr/share/qemu/edk2-x86_64-code.fd",
    "/usr/share/edk2/ovmf/OVMF_CODE.fd",
)
OVMF_VARS_CANDIDATES = (
    "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_VARS.4m.fd",
    "/usr/share/OVMF/OVMF_VARS_4M.fd",
    "/usr/share/OVMF/OVMF_VARS.fd",
    "/usr/share/qemu/edk2-i386-vars.fd",
    "/usr/share/edk2/ovmf/OVMF_VARS.fd",
)


def die(message):
    raise SystemExit(f"crowbar-dev: {message}")


def store_dir(override=None):
    if override is not None:
        return Path(override)
    env = os.environ.get("CROWBAR_DEV_STORE")
    return Path(env) if env else DEFAULT_STORE


def root_helper_socket():
    env = os.environ.get("CROWBAR_ROOT_HELPER_SOCKET")
    return Path(env) if env else DEFAULT_ROOT_HELPER_SOCKET


def detect_lever_thread(cgroup_text=None):
    """Return the Lever thread ID in an ungrouped or project thread."""
    if cgroup_text is None:
        try:
            cgroup_text = Path("/proc/self/cgroup").read_text(encoding="utf-8", errors="replace")
        except OSError:
            return None
    for raw_line in cgroup_text.splitlines():
        parts = raw_line.split(":", 2)
        if len(parts) != 3 or parts[0] != "0":
            continue
        path = parts[2]
        if path.endswith(" (deleted)"):
            path = path[:-len(" (deleted)")]
        marker = "/crowbar-lever/threads/"
        if not path.startswith(marker):
            continue
        parts = path[len(marker):].split("/")
        if parts[0] == ".projects":
            if len(parts) < 3 or not THREAD_NAME_RE.fullmatch(parts[1]):
                continue
            parts = parts[2:]
        thread_id = parts[0]
        if THREAD_NAME_RE.fullmatch(thread_id):
            return thread_id
    return None


def parse_sv_status(output):
    """Parse `sv status` output into (state, pid, uptime_seconds)."""
    for line in output.splitlines():
        match = SV_STATUS_RE.match(line.strip())
        if match:
            state = match.group(1)
            pid = int(match.group(2)) if match.group(2) else None
            seconds = int(match.group(3))
            return state, pid, seconds
    return "unknown", None, None


def parse_lever_working_threads(status_output):
    """Extract active thread IDs from `crowbar-agent status` output."""
    working = set()
    for line in status_output.splitlines():
        stripped = line.strip()
        if not stripped.startswith("Working:"):
            continue
        body = stripped[len("Working:"):].strip().rstrip(".")
        for item in body.split(","):
            tid = item.strip()
            if tid:
                working.add(tid)
    return working


def load_workspace_graph(repo_root):
    """Read root Cargo.toml and member Cargo.tomls for reverse dependency mapping."""
    root_manifest = Path(repo_root) / "Cargo.toml"
    if not root_manifest.exists():
        return {}, {}, set()

    workspace = tomllib.loads(root_manifest.read_text(encoding="utf-8")).get("workspace", {})
    members = workspace.get("members", [])
    shared_deps = workspace.get("dependencies", {})

    dir_to_pkg = {}
    pkg_to_dir = {}
    raw_manifests = {}
    member_dirs = sorted({path for member in members for path in Path(repo_root).glob(member)})
    for member_dir in member_dirs:
        manifest_path = member_dir / "Cargo.toml"
        if not manifest_path.exists():
            continue
        member = member_dir.relative_to(repo_root).as_posix()
        data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        pkg = data.get("package", {}).get("name")
        if not pkg:
            continue
        dir_to_pkg[member] = pkg
        pkg_to_dir[pkg] = member
        raw_manifests[pkg] = data

    rev_deps = {pkg: set() for pkg in pkg_to_dir}
    rev_deps["fulcrum-wire"] = set()
    direct_gpui = set()

    for pkg, data in raw_manifests.items():
        all_deps = {}
        tables = [data, *(t for t in data.get("target", {}).values() if isinstance(t, dict))]
        for table in tables:
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                all_deps.update(table.get(section, {}))
        for dep_key, spec in all_deps.items():
            if isinstance(spec, dict) and spec.get("workspace"):
                spec = shared_deps.get(dep_key, spec)
            dep_name = spec.get("package", dep_key) if isinstance(spec, dict) else dep_key
            if dep_name in ("gpui-pre", "gpui-pre-platform", "gpui-pre-linux", "gpui-pre-wgpu"):
                direct_gpui.add(pkg)
            if dep_name == pkg:
                continue
            if dep_name in rev_deps:
                rev_deps[dep_name].add(pkg)
            elif isinstance(spec, dict) and "path" in spec:
                target_dir = (Path(repo_root) / pkg_to_dir[pkg] / spec["path"]).resolve()
                try:
                    rel = target_dir.relative_to(Path(repo_root).resolve()).as_posix()
                except ValueError:
                    rel = ""
                if rel in dir_to_pkg:
                    rev_deps[dir_to_pkg[rel]].add(pkg)
                elif rel == "compositor/wire":
                    rev_deps["fulcrum-wire"].add(pkg)

    gpui_pkgs = set()
    queue = deque(direct_gpui)
    while queue:
        cur = queue.popleft()
        if cur in gpui_pkgs:
            continue
        gpui_pkgs.add(cur)
        for dependent in rev_deps.get(cur, ()):
            if dependent not in gpui_pkgs:
                queue.append(dependent)

    return dir_to_pkg, rev_deps, gpui_pkgs


def transitive_dependents(seeds, rev_deps):
    affected = set()
    queue = deque(seeds)
    while queue:
        cur = queue.popleft()
        if cur in affected:
            continue
        affected.add(cur)
        for dependent in rev_deps.get(cur, ()):
            if dependent not in affected:
                queue.append(dependent)
    affected.discard("fulcrum-wire")
    return affected


def shippable_programs(include_lab=False):
    return {
        name: project
        for name, project in image.PROGRAMS.items()
        if include_lab or name not in image.LAB_PROGRAMS
    }


def resolve_targets(whats, include_lab=False):
    """Resolve CLI target names into ({program: project}, [layer, ...])."""
    programs = shippable_programs(include_lab=include_lab)
    all_programs = image.PROGRAMS
    projects = sorted(set(programs.values()))
    chosen_programs = {}
    chosen_layers = []

    for raw in whats:
        what = raw.rstrip("/")
        if what in LAYERS:
            if what not in chosen_layers:
                chosen_layers.append(what)
            continue
        if what in all_programs:
            chosen_programs[what] = all_programs[what]
            continue
        matches = [p for p in projects if p == what or p.rsplit("/", 1)[-1] == what]
        if len(matches) != 1:
            die(f"no single program, project, or layer called {what!r}; see `crowbar_dev.py list`")
        chosen_programs.update({n: p for n, p in programs.items() if p == matches[0]})
    return chosen_programs, chosen_layers


def classify_changed_paths(repo_root, paths, include_lab=False):
    """Map changed repository-relative paths into affected programs and layers."""
    repo_root = Path(repo_root)
    programs = shippable_programs(include_lab=include_lab)
    dir_to_pkg, rev_deps, gpui_pkgs = load_workspace_graph(repo_root)
    pkg_to_programs = {}
    for prog_name, proj_dir in programs.items():
        pkg = dir_to_pkg.get(proj_dir)
        if pkg:
            pkg_to_programs.setdefault(pkg, []).append(prog_name)

    member_prefixes = sorted(
        ((f"{d}/", pkg) for d, pkg in dir_to_pkg.items()),
        key=lambda item: len(item[0]),
        reverse=True,
    )

    seed_pkgs = set()
    chosen_programs = {}
    layers = []

    def add_layer(layer):
        if layer not in layers:
            layers.append(layer)

    system_desktop_files = {
        "base/desktop/sudoers",
        "base/desktop/zzz-lock",
        "base/desktop/zzz-clock",
        "base/desktop/power",
        "base/desktop/crowbar-session.sh",
    }

    for raw_path in paths:
        path = raw_path.strip().removeprefix("./")
        if not path:
            continue
        if path.startswith("docs/") or path.startswith("compositor/docs/") or path.startswith(".impeccable/"):
            continue
        if path.endswith(".md") and not path.startswith("base/desktop/skills/"):
            continue

        if path in (".cargo/config.toml", "Cargo.toml", "Cargo.lock"):
            seed_pkgs |= set(dir_to_pkg.values())
            continue

        if path.startswith(("third_party/gpui/patches/", "third_party/gpui/packaging/")):
            seed_pkgs |= gpui_pkgs
            continue

        if path.startswith("compositor/"):
            for prog_name, proj_dir in programs.items():
                if proj_dir == image.COMPOSITOR_PROJECT or proj_dir.startswith(f"{image.COMPOSITOR_PROJECT}/"):
                    chosen_programs[prog_name] = proj_dir
            if path.startswith(("compositor/wire/", "compositor/protocols/", "compositor/Cargo.toml")):
                seed_pkgs.add("fulcrum-wire")
            if path == "compositor/protocols/crowbar-app-tree-v1.xml":
                seed_pkgs |= gpui_pkgs
            continue

        if path.startswith("base/system/") or path in system_desktop_files:
            add_layer("system")
            continue

        if path.startswith("base/desktop/skills/"):
            add_layer("skills")
            continue

        if path.startswith("base/desktop/spelling/"):
            add_layer("spelling")
            continue

        if path.startswith("base/desktop/") and (
            path.endswith("-run") or path.endswith("-finish") or path == "base/desktop/log-run"
        ):
            add_layer("services")
            continue

        if path.startswith("base/desktop/"):
            add_layer("assets")
            continue

        if path == "base/config.json":
            add_layer("packages")
            add_layer("assets")
            add_layer("opencode")
            add_layer("spelling")
            add_layer("void-apps")
            continue

        if path == "base/host/install-desktop.sh":
            for layer in ("system", "services", "assets", "skills", "spelling", "void-apps", "opencode"):
                add_layer(layer)
            continue

        if path == "base/host/install-originals.sh" or path == "base/host/pack-crx3.py":
            add_layer("assets")
            continue

        if path == "base/host/install-spelling.sh":
            add_layer("spelling")
            continue

        if (
            path.startswith("libs/crowbar-actions/recipes/")
            or path.startswith("libs/crowbar-actions/system-files/")
            or path.startswith("libs/crowbar-theme/collection/")
            or path.startswith("libs/crowbar-ui/fonts/")
            or path.startswith("apps/shell/assets/")
            or path.endswith(".desktop")
        ):
            add_layer("assets")

        for prefix, pkg in member_prefixes:
            if path.startswith(prefix):
                seed_pkgs.add(pkg)
                break

    for pkg in transitive_dependents(seed_pkgs, rev_deps):
        for prog_name in pkg_to_programs.get(pkg, ()):
            chosen_programs[prog_name] = programs[prog_name]

    return chosen_programs, layers


def needs_snapshot(programs, layers):
    return bool(set(programs) & SNAPSHOT_PROGRAMS) or bool(set(layers) & SNAPSHOT_LAYERS)


def collect_service_targets(programs, layers):
    """Collect ordered runit services and pkill targets affected by an apply."""
    services = []
    pkills = []
    for name in programs:
        for entry in SERVICE_RESTARTS.get(name, ()):
            if entry.startswith("pkill:"):
                proc = entry[len("pkill:"):]
                if proc not in pkills:
                    pkills.append(proc)
            elif entry not in services:
                services.append(entry)
    if "services" in layers:
        for svc in (
            "crowbar-shell",
            "crowbar-lever",
            "crowbar-transfer",
            "crowbar-recorder",
            "crowbar-vendor-updates",
            "crowbar-zone-suggestions",
            "crowbar-unlock",
            "crowbar-identity",
            "crowbar-ctrl-alt-del",
            "crowbar-root-helper",
            "crowbar-monitor-status",
            "crowbar-pipewire",
            "crowbar-apps",
            "crowbar-compositor",
            "crowbar-launcher",
        ):
            if svc not in services:
                services.append(svc)
    return services, pkills


def partition_restarts(programs, layers, restart_now=False, no_restart=False, caller_thread_id=None):
    """Split affected services into immediate, detached, lever_watchdog, staged, and pkill lists."""
    services, pkills = collect_service_targets(programs, layers)
    plan = {
        "immediate": [],
        "detached": [],
        "lever_watchdog": False,
        "staged": [],
        "pkill": [] if no_restart else list(pkills),
    }
    if no_restart:
        plan["staged"] = list(services)
        return plan

    for svc in services:
        if svc in DISRUPTIVE_SERVICES:
            if restart_now:
                plan["immediate"].append(svc)
            else:
                plan["staged"].append(svc)
        elif svc == "crowbar-lever" and caller_thread_id:
            plan["lever_watchdog"] = True
        elif svc in DETACHED_SERVICES:
            plan["detached"].append(svc)
        else:
            plan["immediate"].append(svc)
    return plan


def programs_for_service(service_name):
    return [
        prog
        for prog, targets in SERVICE_RESTARTS.items()
        if service_name in targets
    ]


def find_ovmf_firmware(code_candidates=OVMF_CODE_CANDIDATES, vars_candidates=OVMF_VARS_CANDIDATES):
    code = next((Path(p) for p in code_candidates if Path(p).is_file()), None)
    vars_path = next((Path(p) for p in vars_candidates if Path(p).is_file()), None)
    return code, vars_path


def ensure_subid_entry(text, username, count=65536):
    """Ensure `username` has a subordinate ID range in /etc/subuid or /etc/subgid content."""
    highest_end = 100000
    lines = text.splitlines()
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        parts = stripped.split(":")
        if len(parts) != 3:
            continue
        name, start_str, count_str = parts
        if name == username:
            return text, False
        try:
            end = int(start_str) + int(count_str)
            if end > highest_end:
                highest_end = end
        except ValueError:
            continue
    addition = f"{username}:{highest_end}:{count}\n"
    if text and not text.endswith("\n"):
        text += "\n"
    return text + addition, True


def write_frame(sock, payload):
    raw = json.dumps(payload, separators=(",", ":")).encode("utf-8")
    if len(raw) > MAX_FRAME_BYTES:
        raise ValueError(f"frame exceeds {MAX_FRAME_BYTES} bytes")
    sock.sendall(struct.pack(">I", len(raw)) + raw)


def read_exact(sock, count):
    chunks = bytearray()
    while len(chunks) < count:
        chunk = sock.recv(count - len(chunks))
        if not chunk:
            raise EOFError("unexpected EOF on root-helper socket")
        chunks.extend(chunk)
    return bytes(chunks)


def read_frame(sock):
    header = read_exact(sock, 4)
    (length,) = struct.unpack(">I", header)
    if length == 0 or length > MAX_FRAME_BYTES:
        raise ValueError(f"invalid frame length {length}")
    return json.loads(read_exact(sock, length).decode("utf-8"))


def run_via_root_helper(socket_path, request, password_fn=None, stdout=None, stderr=None):
    """Send a framed RootRequest to crowbar-root-helper and stream its output."""
    out_stream = sys.stdout if stdout is None else stdout
    err_stream = sys.stderr if stderr is None else stderr
    prompt_password = password_fn
    if prompt_password is None:
        def prompt_password(account, act_text, wrong):
            if not sys.stdin.isatty():
                return None
            if wrong:
                print("Wrong password.", file=err_stream, flush=True)
            else:
                print(act_text, file=err_stream, flush=True)
            try:
                return getpass.getpass(f"[crowbar-root-helper] password for {account}: ")
            except (EOFError, KeyboardInterrupt):
                return None

    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.connect(str(socket_path))
        write_frame(sock, {"version": ROOT_HELPER_VERSION})
        greeting = read_frame(sock)
        if greeting != {"version": ROOT_HELPER_VERSION}:
            raise RuntimeError(f"unexpected root-helper version handshake: {greeting!r}")
        write_frame(sock, request)

        while True:
            reply = read_frame(sock)
            kind = reply.get("reply")
            if kind == "running":
                continue
            if kind == "output":
                text = reply.get("text", "")
                if reply.get("stream") == "stderr":
                    err_stream.write(text)
                    err_stream.flush()
                else:
                    out_stream.write(text)
                    out_stream.flush()
                continue
            if kind == "password":
                pw = prompt_password(
                    reply.get("account", "person"),
                    reply.get("act", ""),
                    bool(reply.get("wrong", False)),
                )
                if pw is None:
                    return False, "cancelled", "Root password prompt cancelled or non-interactive."
                write_frame(sock, {"op": "password", "hex": pw.encode("utf-8").hex()})
                continue
            if kind == "ok":
                return True, "ok", reply.get("result")
            if kind == "status":
                return True, "status", reply
            if kind == "error":
                return False, reply.get("code", "error"), reply.get("message", "root act failed")
            raise RuntimeError(f"unexpected root-helper reply: {reply!r}")


def elevate_command(argv, cwd, snapshot_label=None, dry_run=False):
    """Run a root command through crowbar-root-helper (with sudo fallback off-desktop)."""
    if dry_run:
        if snapshot_label:
            print(f"[dry-run] snapshot: {snapshot_label}")
        print(f"[dry-run] root command: {shlex.join(argv)}")
        return

    if os.geteuid() == 0:
        if snapshot_label:
            take_snapshot(snapshot_label)
        subprocess.run(argv, cwd=cwd, check=True)
        return

    sock_path = root_helper_socket()
    if sock_path.exists():
        command_act = {"kind": "command", "argv": list(argv), "cwd": str(cwd)}
        if snapshot_label:
            request = {
                "op": "batch",
                "acts": [
                    {
                        "kind": "action",
                        "thing": "snapshots",
                        "act": "create",
                        "args": {"label": snapshot_label},
                    },
                    command_act,
                ],
            }
        else:
            request = {"op": "act", "act": command_act}
        try:
            ok, code, detail = run_via_root_helper(sock_path, request)
        except OSError as error:
            print(
                f"crowbar-dev: root helper at {sock_path} unavailable ({error}); falling back to sudo",
                file=sys.stderr,
            )
        else:
            if not ok:
                die(f"root helper refused ({code}): {detail}")
            return

    if snapshot_label:
        take_snapshot(snapshot_label, elevate=("sudo",))
    subprocess.run(["sudo", *argv], cwd=cwd, check=True)


def has_terminal():
    try:
        os.close(os.open("/dev/tty", os.O_RDWR | os.O_NOCTTY))
    except OSError:
        return False
    return True


def stop_without_snapshot(label, reason):
    die(f"stopped without system snapshot `{label}`: {reason}. Pass `--no-snapshot` to go on without one.")


def require_snapshot_prompt(label):
    """Exit unless `crowbar-snapshots` is installed and can ask the person here."""
    if not SNAPSHOTS_CLI.is_file():
        stop_without_snapshot(label, f"{SNAPSHOTS_CLI} is not installed")
    if not has_terminal():
        stop_without_snapshot(
            label, "it is confirmed at a terminal, and there is none here (over SSH, connect with `ssh -t`)"
        )


def take_snapshot(label, elevate=()):
    """Take the system snapshot `label`, or exit."""
    require_snapshot_prompt(label)
    print(f"crowbar-dev: taking system snapshot `{label}` first...", flush=True)
    status = subprocess.run([*elevate, str(SNAPSHOTS_CLI), "create", label], check=False).returncode
    if status == SNAPSHOT_CANCELLED:
        stop_without_snapshot(label, "it was cancelled")
    if status != 0:
        stop_without_snapshot(label, f"crowbar-snapshots exited with status {status}")


def verify_elf_libraries(binary_path):
    """Verify with ldd that every shared library needed by `binary_path` is present."""
    result = subprocess.run(
        ["ldd", str(binary_path)],
        text=True,
        capture_output=True,
        check=False,
    )
    output = (result.stdout or "") + "\n" + (result.stderr or "")
    missing = [line.strip() for line in output.splitlines() if "not found" in line]
    if result.returncode != 0 or missing:
        detail = "\n".join(missing) if missing else output.strip()
        raise RuntimeError(f"{binary_path.name} cannot load on this system:\n{detail}")


def atomic_install_binary(src, name, bin_dir=DEFAULT_BIN_DIR, store=DEFAULT_STORE, check_ldd=True):
    """Atomically install `src` into `bin_dir/name`, keeping `orig/` and `prev/` backups."""
    src = Path(src)
    bin_dir = Path(bin_dir)
    store = Path(store)
    dst = bin_dir / name
    orig_dir = store / "orig"
    prev_dir = store / "prev"
    orig_dir.mkdir(parents=True, exist_ok=True)
    prev_dir.mkdir(parents=True, exist_ok=True)
    bin_dir.mkdir(parents=True, exist_ok=True)

    staged = bin_dir / f".{name}.crowbar-dev.{os.getpid()}.new"
    try:
        shutil.copy2(src, staged)
        staged.chmod(0o755)
        if check_ldd:
            verify_elf_libraries(staged)
        if dst.exists() and not dst.is_symlink():
            orig_copy = orig_dir / name
            if not orig_copy.exists():
                shutil.copy2(dst, orig_copy)
            shutil.copy2(dst, prev_dir / name)
        os.replace(staged, dst)
    finally:
        staged.unlink(missing_ok=True)


def rollback_service_binaries(
    service_name,
    bin_dir=DEFAULT_BIN_DIR,
    store=DEFAULT_STORE,
    installed_binaries=None,
):
    """Restore previous backups for binaries installed in this apply owned by `service_name`."""
    restored = []
    prev_dir = Path(store) / "prev"
    bin_dir = Path(bin_dir)
    candidates = programs_for_service(service_name)
    if installed_binaries is not None:
        allowed = set(installed_binaries)
        candidates = [prog for prog in candidates if prog in allowed]
    for prog in candidates:
        backup = prev_dir / prog
        if not backup.is_file():
            continue
        staged = bin_dir / f".{prog}.rollback.{os.getpid()}"
        try:
            shutil.copy2(backup, staged)
            staged.chmod(0o755)
            os.replace(staged, bin_dir / prog)
            restored.append(prog)
        finally:
            staged.unlink(missing_ok=True)
    return restored


def tail_service_log(service_name, log_dir=DEFAULT_LOG_DIR, lines=12):
    current = Path(log_dir) / service_name / "current"
    if not current.is_file():
        return ""
    try:
        content = current.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return ""
    return "\n".join(content[-lines:])


def restart_and_verify_service(
    service_name,
    service_dir=DEFAULT_SERVICE_DIR,
    bin_dir=DEFAULT_BIN_DIR,
    store=DEFAULT_STORE,
    log_dir=DEFAULT_LOG_DIR,
    installed_binaries=None,
    stability_seconds=4.0,
    poll_interval=0.5,
    sv_runner=None,
    sleep_fn=time.sleep,
):
    """Restart a runit service and auto-rollback its binary if it crashes or crash-loops."""
    svc_path = str(Path(service_dir) / service_name)
    if sv_runner is None:
        def sv_runner(args):
            return subprocess.run(
                ["sv", *args],
                text=True,
                capture_output=True,
                check=False,
            )

    if not Path(svc_path).exists():
        print(f"crowbar-dev: service {svc_path} is not enabled; skipping restart", flush=True)
        return True

    before = sv_runner(["status", svc_path])
    _, old_pid, _ = parse_sv_status(before.stdout)

    restart = sv_runner(["restart", svc_path])
    if restart.returncode != 0:
        print(
            f"crowbar-dev: `sv restart {service_name}` exited {restart.returncode}: "
            f"{(restart.stderr or restart.stdout).strip()}",
            file=sys.stderr,
        )

    observed_pid = None
    crashed = False
    reason = ""
    steps = max(1, int(round(stability_seconds / max(poll_interval, 0.05))))
    for _ in range(steps):
        sleep_fn(poll_interval)
        status = sv_runner(["status", svc_path])
        state, pid, _ = parse_sv_status(status.stdout)
        if state != "run" or pid is None:
            crashed = True
            reason = f"service state became `{state}` ({status.stdout.strip()})"
            break
        if old_pid is not None and pid == old_pid:
            continue
        if observed_pid is None:
            observed_pid = pid
        elif pid != observed_pid:
            crashed = True
            reason = f"service PID changed mid-window ({observed_pid} -> {pid}, crash loop)"
            break

    if not crashed:
        final = sv_runner(["status", svc_path])
        state, pid, _ = parse_sv_status(final.stdout)
        if state != "run" or pid is None:
            crashed = True
            reason = f"service ended up `{state}` ({final.stdout.strip()})"
        elif observed_pid is not None and pid != observed_pid:
            crashed = True
            reason = f"service PID changed at end of check ({observed_pid} -> {pid})"

    if not crashed:
        print(f"{service_name}: restarted and healthy (pid {observed_pid or old_pid})", flush=True)
        return True

    print(f"crowbar-dev: {service_name} failed health check: {reason}", file=sys.stderr)
    log_tail = tail_service_log(service_name, log_dir=log_dir)
    if log_tail:
        print(f"--- /var/log/{service_name}/current ---\n{log_tail}", file=sys.stderr)

    restored = rollback_service_binaries(
        service_name,
        bin_dir=bin_dir,
        store=store,
        installed_binaries=installed_binaries,
    )
    if restored:
        print(
            f"crowbar-dev: automatically rolled back {', '.join(restored)} and restarting {service_name}",
            file=sys.stderr,
        )
        sv_runner(["restart", svc_path])
        append_log(store, f"auto-rollback {service_name} ({','.join(restored)}): {reason}")
    else:
        print(
            f"crowbar-dev: no previous backup available to auto-rollback {service_name}",
            file=sys.stderr,
        )
    return False


def append_log(store, line):
    store = Path(store)
    store.mkdir(parents=True, exist_ok=True)
    stamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    with (store / "log").open("a", encoding="utf-8") as handle:
        handle.write(f"{stamp} {line}\n")


def load_state(store):
    path = Path(store) / "state.json"
    if not path.is_file():
        return {}
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def save_state(store, data):
    store = Path(store)
    store.mkdir(parents=True, exist_ok=True)
    target = store / "state.json"
    tmp = store / f".state.{os.getpid()}.json"
    tmp.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    tmp.chmod(0o644)
    os.replace(tmp, target)


def git_describe(repo_root):
    def git(*args):
        result = subprocess.run(
            ["git", "-C", str(repo_root), *args],
            text=True,
            capture_output=True,
            check=False,
        )
        return result.stdout.strip() if result.returncode == 0 else ""

    commit = git("rev-parse", "HEAD")
    short = git("rev-parse", "--short", "HEAD")
    branch = git("rev-parse", "--abbrev-ref", "HEAD")
    dirty = bool(git("status", "--porcelain", "--untracked-files=no"))
    label = f"{branch}@{short}{'+dirty' if dirty else ''}" if short else "unknown"
    return {"commit": commit, "short": short, "branch": branch, "dirty": dirty, "label": label}


def changed_git_paths(repo_root, since_ref=None):
    """Return repository-relative paths modified since `since_ref` plus working-tree edits."""
    paths = set()
    if since_ref:
        diff = subprocess.run(
            ["git", "-C", str(repo_root), "diff", "--name-only", "--no-renames", since_ref, "--"],
            text=True,
            capture_output=True,
            check=False,
        )
        if diff.returncode == 0:
            paths.update(line.strip() for line in diff.stdout.splitlines() if line.strip())

    status = subprocess.run(
        ["git", "-C", str(repo_root), "status", "--porcelain", "--untracked-files=all"],
        text=True,
        capture_output=True,
        check=False,
    )
    if status.returncode == 0:
        for line in status.stdout.splitlines():
            if len(line) < 4:
                continue
            entry = line[3:].strip()
            if " -> " in entry:
                entry = entry.split(" -> ", 1)[1]
            if entry:
                paths.add(entry)
    return sorted(paths)


def build_env(repo_root, toolchain, needs_gpui):
    env = dict(os.environ)
    env["PATH"] = f"{toolchain / 'bin'}:{env.get('PATH', '/usr/bin:/bin')}"
    if needs_gpui:
        fontconfig = Path(repo_root) / "base/host/fontconfig.sh"
        result = subprocess.run(
            ["sh", str(fontconfig), tempfile.gettempdir(), "/usr/lib/libfontconfig.so", "/usr/lib/libfreetype.so"],
            text=True,
            capture_output=True,
            check=False,
        )
        if result.returncode == 0 and result.stdout.strip():
            env["PKG_CONFIG"] = result.stdout.strip()
    return env


def build_programs_native(repo_root, programs, profile="release", run_tests=False, dry_run=False):
    """Build selected CrowbarOS binaries natively using the pinned Rust toolchain."""
    if not programs:
        return {}
    repo_root = Path(repo_root)
    _, _, gpui_pkgs = load_workspace_graph(repo_root)
    dir_to_pkg, _, _ = load_workspace_graph(repo_root)

    comp_bins = [
        name for name, proj in programs.items()
        if proj == image.COMPOSITOR_PROJECT or proj.startswith(f"{image.COMPOSITOR_PROJECT}/")
    ]
    ws_bins = [name for name in programs if name not in comp_bins]
    needs_gpui = any(dir_to_pkg.get(programs[name]) in gpui_pkgs for name in ws_bins)

    if dry_run:
        print(f"[dry-run] build profile={profile} compositor={comp_bins} workspace={ws_bins}")
        profile_dir = "debug" if profile == "dev" else "release"
        out = {}
        comp_target = Path(os.environ.get("CARGO_TARGET_DIR", repo_root / "compositor/target"))
        ws_target = Path(os.environ.get("CARGO_TARGET_DIR", repo_root / "target"))
        for name in comp_bins:
            out[name] = comp_target / profile_dir / name
        for name in ws_bins:
            out[name] = ws_target / profile_dir / name
        return out

    toolchain = image.rust_toolchain()
    cargo = str(toolchain / "bin/cargo")
    env = build_env(repo_root, toolchain, needs_gpui)
    profile_flag = [] if profile == "dev" else ["--release"]
    profile_dir = "debug" if profile == "dev" else "release"

    if ws_bins:
        rootfs.run(sys.executable, repo_root / "third_party/gpui/packaging/prepare-gpui.py")

    built = {}
    if comp_bins:
        comp_manifest = repo_root / "compositor/Cargo.toml"
        bin_args = [arg for name in comp_bins for arg in ("--bin", name)]
        rootfs.run(*capacity.command("build", cargo, "build", "--locked", *profile_flag, "--manifest-path", comp_manifest, *bin_args), env=env)
        if run_tests:
            rootfs.run(*capacity.command("test", cargo, "test", "--locked", "--manifest-path", comp_manifest), env=env)
        comp_target = Path(os.environ.get("CARGO_TARGET_DIR", repo_root / "compositor/target"))
        for name in comp_bins:
            built[name] = comp_target / profile_dir / name

    if ws_bins:
        ws_manifest = repo_root / "Cargo.toml"
        settings = ("--config", repo_root / ".cargo/config.toml")
        bin_args = [arg for name in ws_bins for arg in ("--bin", name)]
        rootfs.run(*capacity.command("build", cargo, "build", "--locked", *profile_flag, *settings, "--manifest-path", ws_manifest, *bin_args), env=env)
        if run_tests:
            pkgs = sorted({dir_to_pkg[programs[n]] for n in ws_bins if programs[n] in dir_to_pkg})
            pkg_args = [arg for pkg in pkgs for arg in ("-p", pkg)]
            if pkg_args:
                rootfs.run(*capacity.command("test", cargo, "test", "--locked", *settings, "--manifest-path", ws_manifest, *pkg_args), env=env)
        ws_target = Path(os.environ.get("CARGO_TARGET_DIR", repo_root / "target"))
        for name in ws_bins:
            built[name] = ws_target / profile_dir / name

    return built


def spawn_detached(argv, log_path):
    """Launch a detached helper process in its own session with stdio redirected."""
    log_path = Path(log_path)
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with log_path.open("a", encoding="utf-8") as log_handle:
        subprocess.Popen(
            argv,
            stdin=subprocess.DEVNULL,
            stdout=log_handle,
            stderr=log_handle,
            start_new_session=True,
            close_fds=True,
        )


def run_lever_watchdog(
    thread_id,
    person_uid=image.PERSON_UID,
    timeout=60.0,
    store=DEFAULT_STORE,
    service_dir=DEFAULT_SERVICE_DIR,
    bin_dir=DEFAULT_BIN_DIR,
    log_dir=DEFAULT_LOG_DIR,
    poll_interval=0.5,
    settle_seconds=1.0,
    status_runner=None,
    sv_runner=None,
    sleep_fn=time.sleep,
):
    """Wait until `thread_id` finishes its active Lever turn, then restart crowbar-lever safely."""
    if status_runner is None:
        person = pwd.getpwuid(person_uid).pw_name
        env = {
            "HOME": pwd.getpwuid(person_uid).pw_dir,
            "USER": person,
            "XDG_RUNTIME_DIR": f"/run/user/{person_uid}",
            "PATH": "/usr/local/bin:/usr/bin:/bin",
        }

        def status_runner():
            return subprocess.run(
                ["chpst", "-u", f"{person}:{person}", "/usr/local/bin/crowbar-agent", "status"],
                text=True,
                capture_output=True,
                env=env,
                timeout=5,
                check=False,
            )

    deadline = time.monotonic() + max(0.0, float(timeout))
    waited_idle = False
    while time.monotonic() < deadline:
        try:
            res = status_runner()
        except (OSError, subprocess.SubprocessError):
            break
        if res.returncode != 0:
            break
        working = parse_lever_working_threads(res.stdout)
        if thread_id not in working:
            waited_idle = True
            break
        sleep_fn(poll_interval)

    if waited_idle and settle_seconds > 0:
        sleep_fn(settle_seconds)

    append_log(
        store,
        f"lever-watchdog restarting crowbar-lever (thread={thread_id}, idle={waited_idle})",
    )
    ok = restart_and_verify_service(
        "crowbar-lever",
        service_dir=service_dir,
        bin_dir=bin_dir,
        store=store,
        log_dir=log_dir,
        installed_binaries=("crowbar-lever",),
        sv_runner=sv_runner,
        sleep_fn=sleep_fn,
    )
    return 0 if ok else 1


def run_detached_restart(
    services,
    installed_binaries=None,
    delay=1.5,
    store=DEFAULT_STORE,
    service_dir=DEFAULT_SERVICE_DIR,
    bin_dir=DEFAULT_BIN_DIR,
    log_dir=DEFAULT_LOG_DIR,
):
    if delay > 0:
        time.sleep(delay)
    failed = False
    for svc in services:
        ok = restart_and_verify_service(
            svc,
            service_dir=service_dir,
            bin_dir=bin_dir,
            store=store,
            log_dir=log_dir,
            installed_binaries=installed_binaries,
        )
        if not ok:
            failed = True
    return 1 if failed else 0


def ensure_service_groups():
    """Make each group and account the services' run scripts name that this machine lacks."""
    for group in SERVICE_GROUPS:
        if subprocess.run(["getent", "group", group], stdout=subprocess.DEVNULL, check=False).returncode:
            subprocess.run(["groupadd", "-r", group], check=True)
            print(f"{group}: made the group", flush=True)
    for account in SERVICE_ACCOUNTS:
        if subprocess.run(["getent", "passwd", account], stdout=subprocess.DEVNULL, check=False).returncode:
            subprocess.run(["useradd", "-r", "-M", "-d", "/var/empty", "-s", "/usr/bin/nologin", account], check=True)
            print(f"{account}: made the account", flush=True)


def install_packages(packages):
    subprocess.run(["xbps-install", "-Sy", *packages], check=True)
    subprocess.run(["xbps-pkgdb", "-m", "manual", *packages], check=True)


def run_apply_root(plan_path):
    """Execute the privileged half of an apply or revert plan."""
    plan = json.loads(Path(plan_path).read_text(encoding="utf-8"))
    store = Path(plan.get("store", str(DEFAULT_STORE)))
    bin_dir = Path(plan.get("bin_dir", str(DEFAULT_BIN_DIR)))
    service_dir = Path(plan.get("service_dir", str(DEFAULT_SERVICE_DIR)))
    log_dir = Path(plan.get("log_dir", str(DEFAULT_LOG_DIR)))
    repo_root = Path(plan["repo_root"])
    stamp = plan.get("stamp", "unknown")

    for name, src in plan.get("binaries", {}).items():
        atomic_install_binary(
            Path(src),
            name,
            bin_dir=bin_dir,
            store=store,
            check_ldd=plan.get("check_ldd", True),
        )
        append_log(store, f"apply {name} {stamp}")
        print(f"{name}: installed from {stamp}", flush=True)

    for name, backup_kind in plan.get("reverts", {}).items():
        backup = store / backup_kind / name
        if not backup.is_file():
            print(f"{name}: no {backup_kind} backup found; skipped", flush=True)
            continue
        staged = bin_dir / f".{name}.revert.{os.getpid()}"
        try:
            shutil.copy2(backup, staged)
            staged.chmod(0o755)
            os.replace(staged, bin_dir / name)
        finally:
            staged.unlink(missing_ok=True)
        if backup_kind == "orig":
            backup.unlink(missing_ok=True)
        append_log(store, f"revert {name} ({backup_kind})")
        print(f"{name}: restored from {backup_kind}", flush=True)

    layers = plan.get("layers", [])
    if "packages" in layers:
        packages = plan.get("packages") or list(CFG["packages"])
        print(f"Syncing {len(packages)} Void packages from base/config.json...", flush=True)
        install_packages(packages)
        if Path("/usr/local/bin/crowbar-boot-kernel").is_file():
            subprocess.run(["/usr/local/bin/crowbar-boot-kernel"], check=True)
        append_log(store, f"apply packages ({len(packages)}) {stamp}")

    install_modes = [m for m in layers if m != "packages"]
    if "services" in install_modes:
        ensure_service_groups()
    if install_modes:
        env = dict(os.environ)
        env["REPO_ROOT"] = str(repo_root)
        env["DESKTOP"] = str(repo_root / "base/desktop")
        env["PERSON_UID"] = str(plan.get("person_uid", image.PERSON_UID))
        if plan.get("person"):
            env["PERSON"] = plan["person"]
        if plan.get("nvidia_options"):
            env["NVIDIA_OPTIONS"] = plan["nvidia_options"]
        for key, value in plan.get("extra_env", {}).items():
            env[key] = value
        subprocess.run(
            ["sh", str(repo_root / "base/host/install-desktop.sh"), "/", *install_modes],
            env=env,
            check=True,
        )
        append_log(store, f"apply layers={','.join(install_modes)} {stamp}")
        print(f"Synced layers: {', '.join(install_modes)}", flush=True)

    restarts = plan.get("restarts", {})
    for proc in restarts.get("pkill", []):
        subprocess.run(["pkill", "-x", proc], check=False)
        print(f"{proc}: stopped (D-Bus activates on next use)", flush=True)

    installed_binaries = sorted(plan.get("binaries", {}))
    failed_services = []
    for svc in restarts.get("immediate", []):
        if svc == "crowbar-compositor":
            print("Restarting crowbar-compositor (desktop will lock and apps will close)...", flush=True)
        ok = restart_and_verify_service(
            svc,
            service_dir=service_dir,
            bin_dir=bin_dir,
            store=store,
            log_dir=log_dir,
            installed_binaries=installed_binaries,
        )
        if not ok:
            failed_services.append(svc)

    script = str(Path(__file__).resolve())
    detached = restarts.get("detached", [])
    if detached:
        installed_flags = [
            arg for name in installed_binaries for arg in ("--installed", name)
        ]
        spawn_detached(
            [
                sys.executable,
                script,
                "_detached-restart",
                "--store",
                str(store),
                "--bin-dir",
                str(bin_dir),
                "--service-dir",
                str(service_dir),
                "--log-dir",
                str(log_dir),
                *installed_flags,
                *detached,
            ],
            store / "watchdog.log",
        )
        print(f"Scheduled detached restart for: {', '.join(detached)}", flush=True)

    if restarts.get("lever_watchdog"):
        tid = plan.get("caller_thread_id", "")
        timeout = str(plan.get("lever_timeout", 60))
        spawn_detached(
            [
                sys.executable,
                script,
                "_lever-watchdog",
                "--thread-id",
                tid,
                "--person-uid",
                str(plan.get("person_uid", image.PERSON_UID)),
                "--timeout",
                timeout,
                "--store",
                str(store),
                "--bin-dir",
                str(bin_dir),
                "--service-dir",
                str(service_dir),
                "--log-dir",
                str(log_dir),
            ],
            store / "watchdog.log",
        )
        print(
            f"crowbar-lever: staged; watchdog waiting for thread {tid} turn to finish "
            f"(up to {timeout}s) before restarting",
            flush=True,
        )

    staged_services = restarts.get("staged", [])
    if staged_services:
        print(
            "Staged (not restarted yet): "
            + ", ".join(staged_services)
            + ". Pass `--restart-now` or restart/reboot when ready.",
            flush=True,
        )

    if plan.get("record_state", True) and not failed_services:
        state = load_state(store)
        record = {
            "timestamp": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "git": plan.get("git", {}),
            "binaries": sorted(plan.get("binaries", {})),
            "layers": layers,
        }
        state["last_apply"] = record
        if plan.get("updates_sync_cursor", False):
            state["last_sync"] = record
        existing_staged = set(state.get("staged_services", []))
        for svc in restarts.get("immediate", []) + detached:
            existing_staged.discard(svc)
        if restarts.get("lever_watchdog"):
            existing_staged.discard("crowbar-lever")
        existing_staged.update(staged_services)
        state["staged_services"] = sorted(existing_staged)
        save_state(store, state)

    if failed_services:
        die(f"failed health check and auto-rolled back: {', '.join(failed_services)}")


def run_setup_root(plan_path):
    """Execute the privileged half of `setup`: Void packages, OVMF links, subuid/subgid, kvm group."""
    plan = json.loads(Path(plan_path).read_text(encoding="utf-8"))
    packages = plan["packages"]
    username = plan["person"]
    install_vm = bool(plan.get("install_vm", True))

    print(f"Installing {len(packages)} Void development packages...", flush=True)
    install_packages(packages)
    if plan.get("component") == "gallery":
        return
    if Path("/usr/local/bin/crowbar-boot-kernel").is_file():
        subprocess.run(["/usr/local/bin/crowbar-boot-kernel"], check=True)

    if install_vm:
        code_dest = Path(CFG["firmware_code"])
        vars_dest = Path(CFG["firmware_vars"])
        if not (code_dest.exists() and vars_dest.exists()):
            code_src, vars_src = find_ovmf_firmware()
            if code_src and vars_src:
                code_dest.parent.mkdir(parents=True, exist_ok=True)
                if not code_dest.exists():
                    code_dest.symlink_to(code_src)
                if not vars_dest.exists():
                    vars_dest.symlink_to(vars_src)
                print(f"Linked OVMF firmware into {code_dest.parent}", flush=True)
            else:
                print(
                    f"crowbar-dev: warning: could not find OVMF firmware files for {code_dest}",
                    file=sys.stderr,
                )

        for subfile in (Path("/etc/subuid"), Path("/etc/subgid")):
            current = subfile.read_text(encoding="utf-8") if subfile.exists() else ""
            updated, changed = ensure_subid_entry(current, username)
            if changed:
                subfile.write_text(updated, encoding="utf-8")
                subfile.chmod(0o644)
                print(f"Added subordinate ID range for {username} in {subfile}", flush=True)

        group_check = subprocess.run(["getent", "group", "kvm"], capture_output=True, check=False)
        if group_check.returncode == 0:
            subprocess.run(["usermod", "-aG", "kvm", username], check=True)
            print(f"Added {username} to the kvm group (re-login or reboot for group access to /dev/kvm)", flush=True)


def write_plan_file(plan):
    fd, path = tempfile.mkstemp(prefix="crowbar-dev-plan-", suffix=".json")
    os.close(fd)
    plan_path = Path(path)
    plan_path.chmod(0o600)
    plan_path.write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")
    return plan_path


def ensure_rust_dev_components(toolchain, archive_fn=None, runner=None):
    """Install clippy and rustfmt from the pinned Rust archive into toolchain."""
    toolchain = Path(toolchain)
    tools = (toolchain / "bin" / tool for tool in RUST_DEV_TOOLS)
    if all(tool.is_file() and os.access(tool, os.X_OK) for tool in tools):
        return False
    name = CFG["rust_url"].rsplit("/", 1)[1].removesuffix(".tar.xz")
    archive = (
        archive_fn()
        if archive_fn is not None
        else rootfs.pinned_file(CFG["rust_url"], CFG["rust_sha256"])
    )
    run = runner or rootfs.run
    with tempfile.TemporaryDirectory(prefix=toolchain.name + ".dev.", dir=toolchain.parent) as unpacked:
        with tarfile.open(archive) as tar:
            tar.extractall(unpacked, filter="data")
        run(
            "bash",
            Path(unpacked) / name / "install.sh",
            f"--prefix={toolchain}",
            f"--components={','.join(RUST_DEV_COMPONENTS)}",
            "--disable-ldconfig",
        )
    return True


def link_dev_tool(source, destination):
    if destination.is_symlink():
        if destination.readlink() == source:
            return
    elif destination.exists():
        die(f"cannot link {source} at {destination}. Move the existing file first.")
    with tempfile.TemporaryDirectory(dir=destination.parent) as work:
        staged = Path(work) / destination.name
        staged.symlink_to(source)
        staged.replace(destination)


def tool_path_available(destination, rust_link):
    if destination.is_symlink():
        return destination.readlink() in (rust_link / "bin" / destination.name, rust_link.parent / "dev-cargo")
    return not destination.exists()


def cargo_launcher(directory):
    source = HERE / "host/dev-cargo.sh"
    launcher = directory / "dev-cargo"
    if launcher.is_file() and os.access(launcher, os.X_OK) and launcher.read_bytes() == source.read_bytes():
        return launcher
    with tempfile.TemporaryDirectory(dir=directory) as work:
        staged = Path(work) / launcher.name
        shutil.copy(source, staged)
        staged.replace(launcher)
    return launcher


def link_rust_toolchain(toolchain, home=None):
    """Link the pinned Rust toolchain under ~/.local/share/crowbaros/rust and ~/.local/bin."""
    toolchain = Path(toolchain)
    base_home = Path(home) if home is not None else Path.home()
    link = base_home / ".local/share/crowbaros/rust"
    link.parent.mkdir(parents=True, exist_ok=True)
    link_dev_tool(toolchain, link)

    bin_dir = base_home / ".local/bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    linked = []
    skipped = []
    for tool in RUST_BIN_LINKS:
        src = toolchain / "bin" / tool
        if not src.exists():
            continue
        dest = bin_dir / tool
        if not tool_path_available(dest, link):
            skipped.append(tool)
            continue
        target = cargo_launcher(link.parent) if tool == "cargo" else link / "bin" / tool
        link_dev_tool(target, dest)
        linked.append(tool)
    return link, linked, skipped


def setup_packages(args, packages, *, install_vm=False):
    packages = list(dict.fromkeys([*packages, *(VM_PACKAGES if install_vm else ())]))
    username = pwd.getpwuid(os.getuid()).pw_name
    plan = {
        "component": args.component,
        "packages": packages,
        "person": username,
        "install_vm": install_vm,
    }
    if args.dry_run:
        print(f"[dry-run] Void packages ({len(packages)}): {' '.join(packages)}")
        if install_vm:
            print(f"[dry-run] Configure /etc/subuid, /etc/subgid, OVMF symlinks, and kvm group for {username}")
        return

    plan_path = write_plan_file(plan)
    try:
        elevate_command(
            [os.path.realpath(sys.executable), str(Path(__file__).resolve()), "_setup-root", str(plan_path)],
            cwd=ROOT,
            snapshot_label=None if args.no_snapshot else f"dev-setup-{datetime.now(timezone.utc).strftime('%Y%m%d-%H%M%S')}",
        )
    finally:
        plan_path.unlink(missing_ok=True)


def cmd_setup(args):
    if args.component == "gallery":
        setup_packages(args, GALLERY_PACKAGES)
        return
    kani = args.component == "kani"
    if kani:
        import dev_kani

        home = Path.home()
        for tool in ("cargo", *KANI_BIN_LINKS):
            destination = home / ".local/bin" / tool
            if not args.dry_run and not tool_path_available(destination, home / ".local/share/crowbaros/rust"):
                die(f"Keeping the existing {destination}. Move it before running setup kani.")
        if not all(shutil.which(tool) for tool in ("gcc", "patch")):
            setup_packages(args, CFG["build_packages"])
    else:
        setup_packages(args, [*CFG["build_packages"], *GALLERY_PACKAGES], install_vm=not args.no_vm)
    if args.dry_run:
        print(f"[dry-run] Pinned Rust: {CFG['rust_url']} (+ {', '.join(RUST_DEV_COMPONENTS)})")
        print(f"[dry-run] Link Rust tools into ~/.local/bin: {', '.join(RUST_BIN_LINKS)}")
        if kani:
            print(f"[dry-run] Install Kani {dev_kani.KANI_VERSION} with {dev_kani.KANI_TOOLCHAIN}")
            print("[dry-run] Prepare GPUI and check cargo, cargo fmt, cargo clippy and cargo kani")
        return

    toolchain = image.rust_toolchain()
    ensure_rust_dev_components(toolchain)
    link, linked, skipped = link_rust_toolchain(toolchain)
    print(f"Pinned Rust ready at {toolchain} (linked at {link})")
    if linked:
        print(f"Linked into ~/.local/bin: {', '.join(linked)}")
    if skipped:
        print(
            f"Skipped existing tools in ~/.local/bin: {', '.join(skipped)}",
            file=sys.stderr,
        )
    if kani:
        try:
            rootfs.run(sys.executable, ROOT / "third_party/gpui/packaging/prepare-gpui.py")
            folder = dev_kani.install(toolchain)
            link_dev_tool(folder, link.parent / "kani")
            for tool in KANI_BIN_LINKS:
                link_dev_tool(link.parent / "dev-cargo", home / ".local/bin" / tool)
        except (OSError, subprocess.CalledProcessError, tarfile.TarError) as error:
            detail = f"Exit code {error.returncode}." if isinstance(error, subprocess.CalledProcessError) else str(error)
            die(f"Kani setup stopped. {detail}\nRun base/crowbar_dev.py setup kani to try again.")
        dev_kani.check_tools(toolchain)


def cmd_apply(args):
    store = store_dir(args.store)
    programs = {}
    layers = []

    if args.all:
        programs = shippable_programs(include_lab=args.include_lab)
        layers = list(LAYERS)
    elif args.changed:
        since = args.since
        if not since:
            state = load_state(store)
            since = state.get("last_sync", {}).get("git", {}).get("commit") or "HEAD"
        changed = changed_git_paths(ROOT, since_ref=since)
        if not changed:
            print("Nothing changed since the last apply.")
            return
        programs, layers = classify_changed_paths(ROOT, changed, include_lab=args.include_lab)
        if not programs and not layers:
            print(f"Changed files ({len(changed)}) affect no shipped CrowbarOS binaries or layers.")
            return
    else:
        if not args.what:
            die("specify one or more targets, `--changed`, or `--all`")
        programs, layers = resolve_targets(args.what, include_lab=args.include_lab)

    caller_thread_id = detect_lever_thread()
    restarts = partition_restarts(
        programs,
        layers,
        restart_now=args.restart_now,
        no_restart=args.no_restart,
        caller_thread_id=caller_thread_id,
    )

    print("Apply plan:")
    if programs:
        print("  binaries: " + ", ".join(sorted(programs)))
    if layers:
        print("  layers:   " + ", ".join(layers))
    if restarts["immediate"]:
        print("  restart:  " + ", ".join(restarts["immediate"]))
    if restarts["detached"]:
        print("  detached: " + ", ".join(restarts["detached"]))
    if restarts["lever_watchdog"]:
        print(f"  lever:    deferred watchdog after thread {caller_thread_id} turn finishes")
    if restarts["staged"]:
        print("  staged:   " + ", ".join(restarts["staged"]) + " (pass --restart-now to restart immediately)")

    snapshot_label = None
    if not args.no_snapshot and needs_snapshot(programs, layers):
        snapshot_label = f"dev-apply-{datetime.now(timezone.utc).strftime('%Y%m%d-%H%M%S')}"
        if not args.dry_run and (os.geteuid() == 0 or not root_helper_socket().exists()):
            require_snapshot_prompt(snapshot_label)

    profile = "dev" if args.dev else "release"
    built = build_programs_native(ROOT, programs, profile=profile, run_tests=args.test, dry_run=args.dry_run)

    extra_env = {}
    if not args.dry_run:
        if "spelling" in layers:
            extra_env.update(image.spelling_files())
        if "opencode" in layers:
            extra_env["OPENCODE"] = str(image.opencode())
            extra_env["OPENCODE_LICENSE"] = str(image.opencode_license())
        if "void-apps" in layers:
            extra_env["VOID_APPS"] = str(image.void_apps())

    git_info = git_describe(ROOT)

    plan = {
        "repo_root": str(ROOT),
        "store": str(store),
        "binaries": {name: str(path) for name, path in built.items()},
        "layers": layers,
        "packages": list(CFG["packages"]) if "packages" in layers else [],
        "restarts": restarts,
        "caller_thread_id": caller_thread_id,
        "lever_timeout": args.lever_timeout,
        "person_uid": image.PERSON_UID,
        "person": pwd.getpwuid(os.getuid()).pw_name,
        "nvidia_options": " ".join(CFG.get("nvidia_options", [])),
        "extra_env": extra_env,
        "git": git_info,
        "stamp": git_info["label"],
        "record_state": True,
        "updates_sync_cursor": bool((args.all or args.changed) and not git_info.get("dirty")),
    }

    if args.dry_run:
        elevate_command(
            [os.path.realpath(sys.executable), str(Path(__file__).resolve()), "_apply-root", "<plan.json>"],
            cwd=ROOT,
            snapshot_label=snapshot_label,
            dry_run=True,
        )
        return

    for name, path in built.items():
        if not path.is_file():
            die(f"build did not produce {path}")

    plan_path = write_plan_file(plan)
    try:
        elevate_command(
            [os.path.realpath(sys.executable), str(Path(__file__).resolve()), "_apply-root", str(plan_path)],
            cwd=ROOT,
            snapshot_label=snapshot_label,
        )
    finally:
        plan_path.unlink(missing_ok=True)


def nested_command_args(binary, runtime_dir, uid, extra=()):
    """Build argv for launching Fulcrum's nested backend with required sockets and UIDs."""
    extra_list = list(extra)
    if extra_list and extra_list[0] == "--":
        extra_list = extra_list[1:]
    flags = {arg.split("=", 1)[0] for arg in extra_list if arg.startswith("--")}
    runtime_dir = Path(runtime_dir)
    argv = [str(binary), "--backend", "nested"]
    defaults = (
        ("--shell-socket", str(runtime_dir / "shell.sock")),
        ("--shell-uid", str(uid)),
        ("--apps-socket", str(runtime_dir / "apps.sock")),
        ("--apps-uid", str(uid)),
    )
    for flag, value in defaults:
        if flag not in flags:
            argv.extend([flag, value])
    argv.extend(extra_list)
    return argv


def cmd_nested(args):
    """Build and launch Fulcrum with `--features nested` in a window on the current desktop."""
    toolchain = image.rust_toolchain()
    cargo = str(toolchain / "bin/cargo")
    env = build_env(ROOT, toolchain, needs_gpui=False)
    profile_flag = [] if args.dev else ["--release"]
    profile_dir = "debug" if args.dev else "release"
    manifest = ROOT / "compositor/Cargo.toml"

    rootfs.run(
        *capacity.command("build", cargo, "build", "--locked", *profile_flag, "--manifest-path", manifest,
                          "--features", "nested", "--bin", "crowbar-compositor"),
        env=env,
    )
    comp_target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "compositor/target"))
    binary = comp_target / profile_dir / "crowbar-compositor"
    runtime_base = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()
    nested_dir = Path(tempfile.mkdtemp(prefix="crowbar-nested-", dir=runtime_base))
    nested_dir.chmod(0o700)
    argv = nested_command_args(binary, nested_dir, os.getuid(), args.extra)
    print(f"Launching nested Fulcrum ({binary}) with sockets in {nested_dir}...", flush=True)
    os.execvpe(str(binary), argv, env)


def cmd_status(args):
    store = store_dir(args.store)
    state = load_state(store)
    last = state.get("last_apply")
    if last:
        git_label = last.get("git", {}).get("label", "unknown")
        print(f"Last apply: {last.get('timestamp', '?')} ({git_label})")
    else:
        print("Last apply: none recorded")

    orig_dir = store / "orig"
    overridden = sorted(p.name for p in orig_dir.iterdir()) if orig_dir.is_dir() else []
    print("Overridden binaries (image originals kept in orig/):")
    if overridden:
        for name in overridden:
            print(f"  {name}")
    else:
        print("  (none)")

    staged = state.get("staged_services", [])
    if staged:
        print("Staged services awaiting restart:")
        for svc in staged:
            print(f"  {svc}")

    log_file = store / "log"
    if log_file.is_file():
        tail = log_file.read_text(encoding="utf-8", errors="replace").splitlines()[-10:]
        if tail:
            print("\nRecent apply log:")
            for line in tail:
                print(f"  {line}")

    report = Path("/run/crowbar-monitor/services")
    if report.is_file():
        print("\nDesktop services:")
        for line in report.read_text(encoding="utf-8", errors="replace").splitlines():
            if "crowbar-" in line:
                print(f"  {line}")


def cmd_revert(args):
    store = store_dir(args.store)
    backup_kind = "prev" if args.prev else "orig"
    backup_dir = store / backup_kind
    if args.all:
        if not backup_dir.is_dir():
            print(f"Nothing to revert in {backup_dir}.")
            return
        names = sorted(p.name for p in backup_dir.iterdir() if p.is_file())
    else:
        if not args.what:
            die("name at least one program/project to revert, or pass `--all`")
        programs, layers = resolve_targets(args.what, include_lab=True)
        if layers:
            die("revert restores binaries only; restore system layers via Btrfs snapshot (`crowbar snapshots list`)")
        names = sorted(programs)

    if not names:
        print("Nothing to revert.")
        return

    caller_thread_id = detect_lever_thread()
    restarts = partition_restarts(
        {n: image.PROGRAMS.get(n, "") for n in names},
        [],
        restart_now=args.restart_now,
        no_restart=args.no_restart,
        caller_thread_id=caller_thread_id,
    )
    plan = {
        "repo_root": str(ROOT),
        "store": str(store),
        "reverts": {name: backup_kind for name in names},
        "restarts": restarts,
        "caller_thread_id": caller_thread_id,
        "lever_timeout": args.lever_timeout,
        "person_uid": image.PERSON_UID,
        "record_state": False,
    }
    plan_path = write_plan_file(plan)
    try:
        elevate_command(
            [os.path.realpath(sys.executable), str(Path(__file__).resolve()), "_apply-root", str(plan_path)],
            cwd=ROOT,
        )
    finally:
        plan_path.unlink(missing_ok=True)


def cmd_list(_args):
    print("Programs:")
    for name, project in sorted(shippable_programs().items(), key=lambda kv: (kv[1], kv[0])):
        restarts = SERVICE_RESTARTS.get(name, ())
        disruptive = " [staged unless --restart-now]" if set(restarts) & DISRUPTIVE_SERVICES else ""
        what = ", ".join(restarts) if restarts else "relaunch app"
        print(f"  {project:24} {name:28} -> {what}{disruptive}")
    print("\nLayers:")
    for layer in LAYERS:
        print(f"  {layer}")


def build_parser():
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--store", help="state and backup directory (default: /var/lib/crowbar-dev)")
    sub = parser.add_subparsers(dest="cmd", required=True)

    setup_p = sub.add_parser("setup", help="bootstrap native builds, pinned Rust, gallery tools and VM tooling")
    setup_p.add_argument("component", nargs="?", choices=["gallery", "kani"],
                         help="install only the gallery tools or the pinned verifier with its private nightly")
    setup_p.add_argument("--no-vm", action="store_true", help="skip QEMU, OVMF, subuid/subgid, and kvm setup")
    setup_p.add_argument("--no-snapshot", action="store_true", help="skip automatic pre-setup Btrfs snapshot")
    setup_p.add_argument("--dry-run", action="store_true", help="print what setup would do without changing anything")

    apply_p = sub.add_parser("apply", help="build and apply CrowbarOS changes live")
    apply_p.add_argument("what", nargs="*", help="programs, projects, or layers (`crowbar_dev.py list`)")
    apply_p.add_argument("--changed", action="store_true", help="apply everything changed in git since last apply")
    apply_p.add_argument("--all", action="store_true", help="full live sync of all binaries, assets, services, and packages")
    apply_p.add_argument("--since", help="git ref to diff against with `--changed`")
    apply_p.add_argument("--dev", action="store_true", help="use Cargo dev profile instead of release")
    apply_p.add_argument("--test", action="store_true", help="run cargo test for targeted crates before applying")
    apply_p.add_argument("--no-restart", action="store_true", help="install without restarting services")
    apply_p.add_argument("--restart-now", action="store_true", help="also restart disruptive services (compositor, launcher)")
    apply_p.add_argument("--no-snapshot", action="store_true", help="skip automatic Btrfs snapshot before disruptive/system syncs")
    apply_p.add_argument("--lever-timeout", type=int, default=60, help="seconds to wait for active Lever turn before restart")
    apply_p.add_argument("--include-lab", action="store_true", help="include lab-only programs")
    apply_p.add_argument("--dry-run", action="store_true", help="show plan without building or applying")

    nested_p = sub.add_parser("nested", help="build and launch Fulcrum in a nested window on the current desktop")
    nested_p.add_argument("--dev", action="store_true", help="use Cargo dev profile instead of release")
    nested_p.add_argument("extra", nargs=argparse.REMAINDER, help="extra arguments passed to crowbar-compositor")

    sub.add_parser("status", help="show applied overrides, staged restarts, and desktop service states")

    revert_p = sub.add_parser("revert", help="restore backed-up binaries")
    revert_p.add_argument("what", nargs="*", help="programs or projects to revert")
    revert_p.add_argument("--all", action="store_true", help="revert every backed-up binary")
    revert_p.add_argument("--prev", action="store_true", help="restore previous swap instead of image original")
    revert_p.add_argument("--no-restart", action="store_true", help="restore binaries without restarting services")
    revert_p.add_argument("--restart-now", action="store_true", help="also restart disruptive services")
    revert_p.add_argument("--lever-timeout", type=int, default=60)

    sub.add_parser("list", help="list available programs, projects, and layers")

    apply_root_p = sub.add_parser("_apply-root")
    apply_root_p.add_argument("plan")

    setup_root_p = sub.add_parser("_setup-root")
    setup_root_p.add_argument("plan")

    wd_p = sub.add_parser("_lever-watchdog")
    wd_p.add_argument("--thread-id", required=True)
    wd_p.add_argument("--person-uid", type=int, default=image.PERSON_UID)
    wd_p.add_argument("--timeout", type=float, default=60.0)
    wd_p.add_argument("--store", dest="wd_store", default=str(DEFAULT_STORE))
    wd_p.add_argument("--bin-dir", default=str(DEFAULT_BIN_DIR))
    wd_p.add_argument("--service-dir", default=str(DEFAULT_SERVICE_DIR))
    wd_p.add_argument("--log-dir", default=str(DEFAULT_LOG_DIR))

    dr_p = sub.add_parser("_detached-restart")
    dr_p.add_argument("--store", dest="dr_store", default=str(DEFAULT_STORE))
    dr_p.add_argument("--bin-dir", default=str(DEFAULT_BIN_DIR))
    dr_p.add_argument("--service-dir", default=str(DEFAULT_SERVICE_DIR))
    dr_p.add_argument("--log-dir", default=str(DEFAULT_LOG_DIR))
    dr_p.add_argument("--installed", action="append", default=[])
    dr_p.add_argument("services", nargs="+")

    return parser


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.cmd == "setup":
        cmd_setup(args)
    elif args.cmd == "apply":
        cmd_apply(args)
    elif args.cmd == "nested":
        cmd_nested(args)
    elif args.cmd == "status":
        cmd_status(args)
    elif args.cmd == "revert":
        cmd_revert(args)
    elif args.cmd == "list":
        cmd_list(args)
    elif args.cmd == "_apply-root":
        run_apply_root(args.plan)
    elif args.cmd == "_setup-root":
        run_setup_root(args.plan)
    elif args.cmd == "_lever-watchdog":
        raise SystemExit(
            run_lever_watchdog(
                args.thread_id,
                person_uid=args.person_uid,
                timeout=args.timeout,
                store=args.wd_store,
                service_dir=args.service_dir,
                bin_dir=args.bin_dir,
                log_dir=args.log_dir,
            )
        )
    elif args.cmd == "_detached-restart":
        raise SystemExit(
            run_detached_restart(
                args.services,
                installed_binaries=args.installed,
                store=args.dr_store,
                service_dir=args.service_dir,
                bin_dir=args.bin_dir,
                log_dir=args.log_dir,
            )
        )


if __name__ == "__main__":
    main()
