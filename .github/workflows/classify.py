#!/usr/bin/env python3
"""Classify changed repository paths into the CI jobs they require.

Reads the root Cargo workspace and its member manifests so the reverse
dependency graph between crates can never drift from Cargo.toml. Outputs
key=value pairs for GitHub Actions (`GITHUB_OUTPUT`).

Environment inputs:
  EVENT     GitHub event name (`pull_request`, `push`, `schedule`, ...)
  PR_BASE   Base SHA for `pull_request`
  PR_HEAD   Head SHA for `pull_request`
  PASSED    SHAs `main`'s runs passed on, for `push`
  AFTER     Current SHA for `push`
  GITHUB_OUTPUT  Optional path to append outputs to
"""
from collections import deque
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

from verify import discover_verified_packages

ROOT = Path(__file__).resolve().parents[2]

DOC_PREFIXES = (b"docs/", b"compositor/docs/", b".impeccable/")
DOC_EXACT = {b"LICENSE"}
APPEARANCE_PARTICIPANTS = {
    "crowbar-cli",
    "crowbar-launcher",
    "crowbaros-shell",
    "crowbaros-studio-settings",
    "crowbaros-theme-studio",
    "crowbaros-viewer",
}
SPELLING_PARTICIPANTS = {
    "crowbar-launcher",
    "crowbaros-editor",
    "crowbaros-shell",
    "crowbaros-studio-settings",
}
GLOBAL_FILES = {
    b".cargo/config.toml",
    b"Cargo.toml",
    b"Cargo.lock",
    b"rustfmt.toml",
    b"clippy.toml",
    b".github/workflows/ci.yml",
    b".github/workflows/classify.py",
    b".github/workflows/cache/zstdmt",
    b".github/workflows/prune_builds.py",
}
GPUI_PATCH_PREFIXES = (b"third_party/gpui/patches/", b"third_party/gpui/packaging/")
LAB_SCRIPT_PREFIXES = (
    b"base/checks/",
    b"base/desktop/",
    b"base/host/",
    b"base/system/",
    b"lab/void/",
    b"third_party/gpui/packaging/",
    b"third_party/gpui/patches/",
    b".github/workflows/",
)
LAB_SCRIPT_EXACT = {b"base/config.json"}
BASE_NON_CRATE_PREFIXES = (
    b"base/checks/",
    b"base/desktop/",
    b"base/host/",
    b"base/system/",
)
BOOT_ROOT_EXACT = {
    b"Cargo.toml",
    b"Cargo.lock",
    b".github/workflows/ci.yml",
    b".github/workflows/classify.py",
    b".github/workflows/desktop_key.py",
    b".github/workflows/void_cache.py",
    b"base/config.json",
}
SAFE_LOG_RE = re.compile(rb"[^A-Za-z0-9._/-]")


CONTRACTS = b"compositor/tests/fixtures/"
CONTRACT_READERS = {
    b"compositor/tests/fixtures/app-ids/": ("crowbar-actions", "crowbar-ui", "crowbaros-lever-settings", "crowbaros-shell"),
    b"compositor/tests/fixtures/ctrl-alt-del/": ("crowbar-helpers",),
    b"compositor/tests/fixtures/frames/": ("crowbar-ipc",),
    b"compositor/tests/fixtures/idle-art/": ("crowbar-launcher",),
    b"compositor/tests/fixtures/root-helper-ask/": ("crowbar-helpers", "crowbar-ipc"),
    b"compositor/tests/fixtures/settings-bridge/": ("crowbar-actions", "crowbar-protocol", "crowbaros-shell"),
    b"compositor/tests/fixtures/shell-control/": (
        "crowbar-actions", "crowbar-protocol", "crowbar-theme", "crowbaros-shell",
    ),
    b"compositor/tests/fixtures/shell-layers/": ("crowbaros-shell",),
    b"compositor/tests/fixtures/thread-cgroup/": ("crowbar-ipc",),
    b"compositor/tests/fixtures/tree-acts/": ("crowbar-lever", "crowbar-ui"),
    b"compositor/tests/fixtures/tree-limits/": ("crowbar-lever",),
    b"compositor/tests/fixtures/unlock-authority/": ("crowbar-helpers",),
    b"compositor/tests/fixtures/window-geometry/": ("crowbar-actions",),
}


# Files outside a crate's own directory that the crate's sources embed with include_str! or include_bytes!.
EMBEDDED_READERS = {
    b"DESIGN.md": ("crowbar-theme",),
    b"LICENSE": ("crowbar-theme",),
    b"base/checks/portal_settings.json": ("crowbar-portal",),
    b"base/desktop/foot.ini": ("crowbar-theme",),
    b"base/desktop/ghostty/config": ("crowbar-theme",),
    b"base/desktop/ghostty/ghostty.conf": ("crowbar-theme",),
    b"base/desktop/monitor-status-run": ("crowbar-protocol",),
    b"base/desktop/skills/crowbaros/github.md": ("crowbar-lever",),
    b"base/desktop/skills/crowbaros/system.md": ("crowbar-actions",),
    b"base/desktop/spelling/SHA256SUMS": ("crowbar-spelling",),
    b"base/desktop/thread-profile.sh": ("crowbar-actions",),
    b"base/system/04-crowbar-snapshots.sh": ("crowbar-helpers",),
}

# Directories outside a crate's own directory that the crate's tests read at run time.
TEST_READ_PREFIXES = {
    b"apps/calc/packaging/": ("crowbar-actions",),
    b"apps/editor/packaging/": ("crowbar-actions",),
    b"apps/files/packaging/": ("crowbar-actions",),
    b"apps/lever-settings/packaging/": ("crowbar-actions",),
    b"apps/monitor/packaging/": ("crowbar-actions",),
    b"apps/shell/assets/": ("crowbar-theme",),
    b"apps/software/packaging/": ("crowbar-actions",),
    b"apps/studio-settings/packaging/": ("crowbar-actions",),
    b"apps/theme-studio/packaging/": ("crowbar-actions",),
    b"apps/transfer/packaging/": ("crowbar-actions",),
    b"apps/viewer/packaging/": ("crowbar-actions",),
    b"base/desktop/icons/": ("crowbar-ui",),
    b"base/desktop/themes/": ("crowbar-theme",),
    b"compositor/assets/cursors/": ("crowbar-ui",),
    b"compositor/assets/icons/": ("crowbar-ui",),
}

# Documents a crate's tests read: a change to one is a change to what those tests check.
DOCS_TESTS_READ = {
    b"docs/appearance/theme-spec.md": ("crowbar-theme",),
    b"lever/README.md": ("crowbar-lever",),
    b"libs/crowbar-actions/recipes/ICONS.md": ("crowbar-actions",),
    b"libs/crowbar-ui/assets/icons/README.md": ("crowbar-ui",),
}

# Rust sources a Python unit test under base/ or lab/void/ reads, itself or through the script it tests, to hold a value stated in several places together.
SCRIPT_TEST_SOURCES = {
    b"apps/shell/src/control_server.rs",
    b"apps/shell/src/notifications/link.rs",
    b"apps/shell/src/quote_intake.rs",
    b"apps/shell/src/unlock.rs",
    b"base/helpers/src/boot_kernel.rs",
    b"base/helpers/src/ctrl_alt_del.rs",
    b"base/helpers/src/root_helper/mod.rs",
    b"base/helpers/src/shell_connect.rs",
    b"base/helpers/src/unlock.rs",
    b"base/launcher/src/accessibility_bus.rs",
    b"base/launcher/src/idle/mod.rs",
    b"base/notify/src/main.rs",
    b"base/person/src/account.rs",
    b"base/person/src/app_environment.rs",
    b"compositor/src/ask/mod.rs",
    b"compositor/src/model/ask_act.rs",
    b"compositor/src/policy.rs",
    b"compositor/tests/suite/table.rs",
    b"lever/src/opencode/review.rs",
    b"libs/crowbar-actions/src/apps/output.rs",
    b"libs/crowbar-actions/src/idle_art.rs",
    b"libs/crowbar-actions/src/idle_art/edition.rs",
    b"libs/crowbar-actions/src/vendor_apps/catalog/void_apps.rs",
    b"libs/crowbar-actions/src/windows/door.rs",
    b"libs/crowbar-ipc/src/cgroup.rs",
    b"libs/crowbar-ipc/src/root_helper.rs",
    b"libs/crowbar-ipc/src/settings_bridge.rs",
    b"libs/crowbar-protocol/src/launcher.rs",
    b"libs/crowbar-protocol/src/lever/desktop.rs",
    b"libs/crowbar-protocol/src/notifications.rs",
    b"libs/crowbar-protocol/src/quote.rs",
    b"libs/crowbar-protocol/src/recorder.rs",
    b"libs/crowbar-protocol/src/settings/mod.rs",
    b"libs/crowbar-theme/src/builtin.rs",
}

LEVER_JOB_INPUTS = (b".github/workflows/harness_releases.json", b".github/workflows/harnesses.py")

# Base's image carries the stub model for its boot check, though the file lives with the lab's scripts.
BOOT_CHECK_INPUTS = (b"lab/void/stub_model.py",)


def sanitize(path_bytes):
    """Render arbitrary path bytes as safe ASCII with no runner command tokens."""
    return SAFE_LOG_RE.sub(b"?", path_bytes).decode("ascii")


SHIPPED_MARKDOWN_PREFIXES = (b"base/desktop/skills/",)


def is_doc(path_bytes):
    if any(path_bytes.startswith(prefix) for prefix in SHIPPED_MARKDOWN_PREFIXES):
        return False
    return (
        path_bytes.endswith(b".md")
        or path_bytes in DOC_EXACT
        or any(path_bytes.startswith(prefix) for prefix in DOC_PREFIXES)
    )


def is_program_by_its_place(path_bytes):
    """Whether Cargo takes this file as a program with no manifest naming
    it. Base's Python tests list every program Cargo builds."""
    return b"/src/bin/" in path_bytes


def is_base_shell(repo_root, path_bytes):
    if not path_bytes.startswith(b"base/"):
        return False
    path = repo_root / os.fsdecode(path_bytes)
    if path.is_symlink() or not path.is_file():
        return False
    if path_bytes.endswith(b".sh"):
        return True
    with path.open("rb") as source:
        return source.read(9) == b"#!/bin/sh"


def load_workspace_graph(repo_root):
    """Read root Cargo.toml and member Cargo.tomls to map paths, deps, and GPUI usage."""
    root_manifest = repo_root / "Cargo.toml"
    if not root_manifest.exists():
        return {}, {}, set()

    workspace = tomllib.loads(root_manifest.read_text()).get("workspace", {})
    members = workspace.get("members", [])
    shared_deps = workspace.get("dependencies", {})

    dir_to_pkg = {}
    pkg_to_dir = {}
    raw_manifests = {}
    member_dirs = sorted({path for member in members for path in repo_root.glob(member)})
    for member_dir in member_dirs:
        manifest_path = member_dir / "Cargo.toml"
        if not manifest_path.exists():
            continue
        member = member_dir.relative_to(repo_root).as_posix()
        data = tomllib.loads(manifest_path.read_text())
        pkg = data.get("package", {}).get("name")
        if not pkg:
            continue
        norm = Path(member).as_posix()
        dir_to_pkg[norm] = pkg
        pkg_to_dir[pkg] = norm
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
                target_dir = (repo_root / pkg_to_dir[pkg] / spec["path"]).resolve()
                try:
                    rel = target_dir.relative_to(repo_root.resolve()).as_posix()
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


LEVER_SHARES = 3
TESTED_OUTSIDE_CRATES = {"crowbar-lever", "xtask"}
DEPOT = "depot-ubuntu-24.04-8"
GITHUB = "ubuntu-24.04"


def on_depot(env):
    """Whether Depot is switched on and may run this event: a pull request from this
    repository. A fork's may not, and main runs on GitHub for free."""
    return (env.get("CI_DEPOT") == "on" and env.get("EVENT") == "pull_request"
            and bool(env.get("REPO")) and env.get("PR_REPO") == env.get("REPO"))


def with_runners(legs, env):
    """Each leg with its runner. Depot costs money, so it takes only the two that would finish last."""
    depot = on_depot(env)
    return [{"suite": leg, "runner": DEPOT if depot and leg in ("Shell", "Viewer") else GITHUB} for leg in legs]


def rust_legs(outputs):
    """The runners Rust needs."""
    packages = outputs["rust_packages"].split()
    if not packages:
        return []
    if "crowbar-lever" in packages:
        lever = [f"Lever {share} of {LEVER_SHARES}" for share in range(1, LEVER_SHARES + 1)]
        return ["Lint", "Crates", *lever, "Codex oldest", "Codex newest"]
    return ["Lint", "Crates", *(["Remote"] if "crowbar-remote" in packages else [])]


def sandbox_only(outputs, event):
    """Whether Crates runs its sandbox check alone, which needs no Rust: a pull request that
    selects crates, all of them tested by other jobs. Main may add crates after a cache miss."""
    packages = set(outputs["rust_packages"].split())
    return event == "pull_request" and bool(packages) and packages <= TESTED_OUTSIDE_CRATES


def interface_legs(outputs, event):
    """The runners Interface needs. Outside a pull request it tests every app."""
    packages = set(outputs["interface_packages"].split())
    desktop = "true" in (outputs["saved_appearance"], outputs["spelling_desktop"])
    if not packages and not desktop:
        return []
    whole = event != "pull_request"
    legs = {
        "Lint": whole or packages,
        "Apps": whole or packages - {"crowbaros-shell", "crowbaros-viewer"},
        "Shell": whole or "crowbaros-shell" in packages,
        "Viewer": whole or "crowbaros-viewer" in packages,
        "Desktop": desktop,
    }
    return [leg for leg, needed in legs.items() if needed]


def last_passed(repo_root, env):
    """The newest commit before this push's that a run of main passed on, or None.

    A push is compared with it, so a run covers every merge since then: those whose
    runs GitHub replaced while they waited, and those whose runs failed. A run from
    before this rule covered its own merge alone, so its pass does not count."""
    passed = set(env.get("PASSED", "").split())
    history = subprocess.run(["git", "rev-list", env.get("AFTER") or "HEAD"], cwd=repo_root,
                             check=True, capture_output=True, text=True).stdout.split()

    def covered_every_merge(sha):
        rule = ["git", "grep", "-q", "def last_passed(", sha, "--", ".github/workflows/classify.py"]
        return subprocess.run(rule, cwd=repo_root).returncode == 0

    return next((sha for sha in history[1:] if sha in passed and covered_every_merge(sha)), None)


def changed_files(repo_root, env):
    event = env.get("EVENT", "")
    pr_base = env.get("PR_BASE", "")
    pr_head = env.get("PR_HEAD", "")
    after = env.get("AFTER", "")

    if event == "pull_request":
        cmd = ["git", "diff", "-z", "--name-only", "--no-renames", f"{pr_base}...{pr_head}"]
        full = False
    elif event == "push" and (before := last_passed(repo_root, env)):
        cmd = ["git", "diff", "-z", "--name-only", "--no-renames", before, after]
        full = False
    else:
        cmd = ["git", "ls-files", "-z"]
        full = True

    out = subprocess.run(cmd, cwd=repo_root, check=True, capture_output=True).stdout
    paths = [p for p in out.split(b"\0") if p]
    return paths, full


def classify(repo_root, env):
    dir_to_pkg, rev_deps, gpui_pkgs = load_workspace_graph(repo_root)
    all_pkgs = set(dir_to_pkg.values())
    non_gpui_all = sorted(all_pkgs - gpui_pkgs)
    gpui_all = sorted(gpui_pkgs)
    # Match longest member path first so lever/client precedes lever.
    member_prefixes = sorted(
        ((f"{d}/".encode("ascii"), pkg) for d, pkg in dir_to_pkg.items()),
        key=lambda item: len(item[0]),
        reverse=True,
    )

    verified = discover_verified_packages(repo_root)
    paths, full = changed_files(repo_root, env)
    if full or env.get("EVENT") == "schedule":
        return {
            "code": "true",
            "lab_scripts": "true",
            "hone": "true",
            "compositor": "true",
            "boot": "true",
            "rust_packages": " ".join(non_gpui_all),
            "interface_packages": " ".join(gpui_all),
            "saved_appearance": "true",
            "spelling_desktop": "true",
            "verify_packages": " ".join(sorted(verified)),
        }, []

    code = False
    lab_scripts = False
    hone = False
    compositor = False
    boot = False
    verify_all = False
    contract_readers = set()
    seed_pkgs = set()
    logs = []

    for f in paths:
        shell = is_base_shell(repo_root, f)
        if is_doc(f) and not shell:
            readers = all_pkgs.intersection(DOCS_TESTS_READ.get(f, ()) + EMBEDDED_READERS.get(f, ()))
            if readers:
                logs.append(f"read by tests: {sanitize(f)}")
                code = True
                seed_pkgs.update(readers)
            continue
        logs.append(f"code: {sanitize(f)}")
        code = True
        if shell or f.endswith(b".py") or f in SCRIPT_TEST_SOURCES:
            lab_scripts = True

        if f.startswith(b"hone/"):
            hone = True
            continue
        if f in (b".github/workflows/ci.yml", b".github/workflows/classify.py"):
            hone = True

        matched = False

        if f in GLOBAL_FILES:
            lab_scripts = True
            boot = True
            verify_all = True
            seed_pkgs |= all_pkgs
            matched = True

        if f == b".github/workflows/verify.py":
            verify_all = True

        if f in BOOT_ROOT_EXACT:
            boot = True

        if f in LEVER_JOB_INPUTS:
            seed_pkgs.update(all_pkgs.intersection({"crowbar-lever"}))

        if f in (b".cargo/config.toml", b"rustfmt.toml", b"clippy.toml", b"compositor/deny.toml", b"compositor/clippy.toml"):
            if f in (b"rustfmt.toml", b"clippy.toml") and "xtask" in all_pkgs:
                seed_pkgs.add("xtask")
            compositor = True
            matched = True

        if f == b"deny.toml":
            if "xtask" in all_pkgs:
                seed_pkgs.add("xtask")
            matched = True

        if f == b"Cargo.toml" or f.endswith(b"/Cargo.toml"):
            if "xtask" in all_pkgs:
                seed_pkgs.add("xtask")
            lab_scripts = True

        if is_program_by_its_place(f):
            lab_scripts = True

        if f == b".github/workflows/compositor.yml" or f.startswith(b"compositor/"):
            compositor = True
            boot = True
            if f.startswith((b"compositor/wire/", b"compositor/protocols/")) or f == b"compositor/Cargo.toml":
                seed_pkgs.add("fulcrum-wire")
            if f == b"compositor/protocols/crowbar-app-tree-v1.xml":
                seed_pkgs |= gpui_pkgs
            known_contract = False
            for contract, readers in CONTRACT_READERS.items():
                if f.startswith(contract):
                    contract_readers.update(readers)
                    known_contract = True
            if f.startswith(CONTRACTS) and not known_contract:
                lab_scripts = True
            matched = True

        if f == b"base/host/fontconfig.sh" or f.startswith(GPUI_PATCH_PREFIXES):
            seed_pkgs |= gpui_pkgs
            boot = True
            matched = True

        if (
            f in LAB_SCRIPT_EXACT
            or f.endswith(b".desktop")
            or any(f.startswith(prefix) for prefix in LAB_SCRIPT_PREFIXES)
            or (f.startswith(b"base/") and b"/" not in f[5:] and f.endswith(b".py"))
        ):
            lab_scripts = True
            matched = True

        if any(f.startswith(prefix) for prefix in BASE_NON_CRATE_PREFIXES) or (
            f.startswith(b"base/") and b"/" not in f[5:]
        ):
            boot = True
            matched = True

        if f in BOOT_CHECK_INPUTS:
            boot = True

        seed_pkgs.update(all_pkgs.intersection(EMBEDDED_READERS.get(f, ())))
        for prefix, readers in TEST_READ_PREFIXES.items():
            if f.startswith(prefix):
                seed_pkgs.update(all_pkgs.intersection(readers))

        for prefix, pkg in member_prefixes:
            if f.startswith(prefix):
                seed_pkgs.add(pkg)
                if pkg != "xtask":
                    boot = True
                matched = True
                break

        if not matched:
            # Fail safe on unknown non-doc files by running lab scripts and all workspace crates.
            lab_scripts = True
            seed_pkgs |= all_pkgs

    affected = transitive_dependents(seed_pkgs, rev_deps)
    affected |= all_pkgs.intersection(contract_readers)
    rust_pkgs = sorted(affected - gpui_pkgs)
    iface_pkgs = sorted(affected & gpui_pkgs)
    if verify_all:
        verify_pkgs = sorted(verified)
    else:
        verify_pkgs = sorted(
            pkg
            for pkg, manifest in verified.items()
            if (manifest == "Cargo.toml" and pkg in affected)
            or (manifest == "compositor/Cargo.toml" and compositor)
        )

    return {
        "code": "true" if code else "false",
        "lab_scripts": "true" if lab_scripts else "false",
        "hone": "true" if hone else "false",
        "compositor": "true" if compositor else "false",
        "boot": "true" if boot else "false",
        "rust_packages": " ".join(rust_pkgs),
        "interface_packages": " ".join(iface_pkgs),
        "saved_appearance": "true" if affected & APPEARANCE_PARTICIPANTS else "false",
        "spelling_desktop": "true" if affected & SPELLING_PARTICIPANTS else "false",
        "verify_packages": " ".join(verify_pkgs),
    }, logs


def main():
    repo_root = Path(os.environ.get("CLASSIFY_REPO", str(Path.cwd()))).resolve()
    if os.environ.get("EVENT") == "push":
        before = last_passed(repo_root, os.environ)
        print(f"Tests what changed since {before}, the last commit main passed on." if before
              else "Tests everything: no earlier commit is known to have passed on main.")
    outputs, logs = classify(repo_root, os.environ)
    outputs["rust_legs"] = json.dumps(rust_legs(outputs))
    outputs["sandbox_only"] = "true" if sandbox_only(outputs, os.environ.get("EVENT")) else "false"
    interface = interface_legs(outputs, os.environ.get("EVENT"))
    outputs["interface_legs"] = json.dumps(with_runners(interface, os.environ))
    for line in logs:
        print(line)
    lines = [f"{k}={v}" for k, v in outputs.items()]
    for line in lines:
        print(line)
    out_path = os.environ.get("GITHUB_OUTPUT")
    if out_path:
        with open(out_path, "a", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
