#!/usr/bin/env python3
"""Run Kani formal verification harnesses across CrowbarOS workspaces.

Discovers crates containing `#[kani::proof]` harnesses across both the root
Cargo workspace and `compositor/`, checks the pinned Kani version, runs Kani
with per-harness and per-package timeouts, and fails closed if verification
fails, times out, is incomplete, or verifies zero harnesses.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]

KANI_VERSION = "0.68.0"
KANI_TOOLCHAIN = "nightly-2026-08-21"
KANI_LINUX_X86_64_URL = (
    "https://github.com/model-checking/kani/releases/download/"
    f"kani-{KANI_VERSION}/kani-{KANI_VERSION}-x86_64-unknown-linux-gnu.tar.gz"
)
KANI_LINUX_X86_64_SHA256 = "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3"
KANI_SETUP = (
    "On CrowbarOS, run\n"
    "  base/crowbar_dev.py setup kani\n"
    "On other systems with rustup, run\n"
    f"  cargo install --locked kani-verifier --version {KANI_VERSION}\n"
    "  cargo kani setup"
)

DEFAULT_HARNESS_TIMEOUT = 120
DEFAULT_PACKAGE_TIMEOUT = 600

PROOF_ATTR_RE = re.compile(r"#\[\s*kani::proof\b")
VERSION_RE = re.compile(r"Kani Rust Verifier\s+([0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?)")
SUMMARY_RE = re.compile(
    r"Complete - (\d+) successfully verified harnesses, (\d+) failures, (\d+) total\."
)


def _strip_line_comments(text):
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


def _workspace_packages(repo_root, workspace_manifest_rel):
    """Map package name -> (crate_dir, manifest_rel) for one Cargo workspace."""
    manifest_path = repo_root / workspace_manifest_rel
    if not manifest_path.is_file():
        return {}
    workspace_dir = manifest_path.parent
    data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    members = list(data.get("workspace", {}).get("members", []))

    packages = {}
    root_pkg = data.get("package", {}).get("name")
    if root_pkg:
        packages[root_pkg] = (workspace_dir, workspace_manifest_rel)

    for pattern in members:
        for member_dir in sorted(workspace_dir.glob(pattern)):
            member_manifest = member_dir / "Cargo.toml"
            if not member_manifest.is_file():
                continue
            member_data = tomllib.loads(member_manifest.read_text(encoding="utf-8"))
            pkg = member_data.get("package", {}).get("name")
            if pkg:
                packages[pkg] = (member_dir, workspace_manifest_rel)
    return packages


def all_workspace_packages(repo_root):
    """Map every package across both workspaces to (crate_dir, workspace_manifest_rel)."""
    packages = _workspace_packages(repo_root, "Cargo.toml")
    packages.update(_workspace_packages(repo_root, "compositor/Cargo.toml"))
    return packages


def _crate_has_proofs(repo_root, crate_dir, all_dirs):
    rel_crate = crate_dir.relative_to(repo_root).as_posix()
    nested = [
        d for d in all_dirs
        if d != rel_crate and d.startswith(f"{rel_crate}/")
    ]
    for source in sorted(crate_dir.rglob("*.rs")):
        rel = source.relative_to(repo_root).as_posix()
        parts = Path(rel).parts
        if "target" in parts or "gpui-source" in parts:
            continue
        if any(rel.startswith(f"{child}/") for child in nested):
            continue
        text = _strip_line_comments(source.read_text(encoding="utf-8"))
        if PROOF_ATTR_RE.search(text):
            return True
    return False


def discover_verified_packages(repo_root):
    """Return {package_name: workspace_manifest_rel} for crates with `#[kani::proof]`."""
    packages = all_workspace_packages(repo_root)
    all_dirs = [
        crate_dir.relative_to(repo_root).as_posix()
        for crate_dir, _ in packages.values()
    ]
    verified = {}
    for pkg, (crate_dir, manifest_rel) in sorted(packages.items()):
        if _crate_has_proofs(repo_root, crate_dir, all_dirs):
            verified[pkg] = manifest_rel
    return verified


def parse_kani_version(output):
    match = VERSION_RE.search(output)
    return match.group(1) if match else None


def parse_kani_summary(output):
    """Return (passed, failed, total) from Kani's summary line, or None if missing."""
    matches = SUMMARY_RE.findall(output)
    if not matches:
        return None
    passed, failed, total = (int(value) for value in matches[-1])
    return passed, failed, total


def check_kani_available(allow_version_mismatch=False):
    if not shutil.which("cargo-kani"):
        return f"Kani {KANI_VERSION} is required for formal verification.\n{KANI_SETUP}"
    try:
        version_run = subprocess.run(
            ["cargo", "kani", "--version"],
            capture_output=True,
            text=True,
            timeout=30,
        )
    except subprocess.TimeoutExpired:
        return "Timed out checking `cargo kani --version`."
    except OSError as error:
        return f"Could not run `cargo kani --version`. {error}\n{KANI_SETUP}"
    if version_run.returncode != 0:
        detail = (version_run.stderr or version_run.stdout).strip()
        return f"`cargo kani --version` failed (exit {version_run.returncode}): {detail}\n{KANI_SETUP}"
    found = parse_kani_version(version_run.stdout)
    if found is None:
        return f"Could not determine Kani version from: {version_run.stdout.strip()!r}\n{KANI_SETUP}"
    if not allow_version_mismatch and found != KANI_VERSION:
        return f"Expected Kani {KANI_VERSION}, found {found}.\n{KANI_SETUP}"
    return None


def verify_package(
    repo_root,
    package,
    manifest_rel,
    *,
    harnesses=(),
    harness_timeout=DEFAULT_HARNESS_TIMEOUT,
    package_timeout=DEFAULT_PACKAGE_TIMEOUT,
    jobs=None,
    inherit=(),
):
    """Run Kani on one package and return (ok, summary_dict, error_message)."""
    cmd = [
        "cargo",
        "kani",
        "--manifest-path",
        str(repo_root / manifest_rel),
        "-p",
        package,
        "-Z",
        "unstable-options",
        "--harness-timeout",
        f"{harness_timeout}s",
        "--output-format",
        "terse",
    ]
    if jobs is None:
        cmd.append("-j")
    else:
        cmd.extend(["-j", str(jobs)])
    for harness in harnesses:
        cmd.extend(["--harness", harness])

    environment = dict(os.environ)
    if jobs is not None:
        environment["CARGO_BUILD_JOBS"] = str(jobs)
    start = time.monotonic()
    try:
        proc = subprocess.run(
            cmd,
            cwd=repo_root,
            capture_output=True,
            text=True,
            timeout=package_timeout,
            env=environment,
            pass_fds=inherit,
        )
    except subprocess.TimeoutExpired as err:
        elapsed = time.monotonic() - start
        if err.stdout:
            sys.stdout.write(err.stdout if isinstance(err.stdout, str) else err.stdout.decode("utf-8", "replace"))
        if err.stderr:
            sys.stderr.write(err.stderr if isinstance(err.stderr, str) else err.stderr.decode("utf-8", "replace"))
        return (
            False,
            {"package": package, "passed": 0, "failed": 0, "total": 0, "seconds": elapsed},
            f"{package}: verification timed out after {package_timeout}s",
        )

    elapsed = time.monotonic() - start
    if proc.stdout:
        sys.stdout.write(proc.stdout)
        sys.stdout.flush()
    if proc.stderr:
        sys.stderr.write(proc.stderr)
        sys.stderr.flush()

    combined = f"{proc.stdout}\n{proc.stderr}"
    summary = parse_kani_summary(combined)
    if proc.returncode != 0:
        passed, failed, total = summary if summary is not None else (0, 0, 0)
        return (
            False,
            {"package": package, "passed": passed, "failed": failed, "total": total, "seconds": elapsed},
            f"{package}: `cargo kani` exited with status {proc.returncode}",
        )
    if summary is None:
        return (
            False,
            {"package": package, "passed": 0, "failed": 0, "total": 0, "seconds": elapsed},
            f"{package}: Kani produced no completed verification summary (missing or zero harnesses)",
        )
    passed, failed, total = summary
    if total == 0:
        return (
            False,
            {"package": package, "passed": passed, "failed": failed, "total": total, "seconds": elapsed},
            f"{package}: verified 0 harnesses; refusing to pass an empty verification run",
        )
    if failed != 0 or passed != total:
        return (
            False,
            {"package": package, "passed": passed, "failed": failed, "total": total, "seconds": elapsed},
            f"{package}: incomplete verification ({passed}/{total} passed, {failed} failed)",
        )
    return (
        True,
        {"package": package, "passed": passed, "failed": failed, "total": total, "seconds": elapsed},
        None,
    )


def _write_step_summary(results):
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if not summary_path or not results:
        return
    lines = [
        "### Formal verification (Kani)",
        "",
        "| Package | Passed | Failed | Total | Time (s) |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for row in results:
        lines.append(
            f"| {row['package']} | {row['passed']} | {row['failed']} | {row['total']} | {row['seconds']:.2f} |"
        )
    with open(summary_path, "a", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n\n")


def main(argv=None, repo_root=ROOT):
    parser = argparse.ArgumentParser(description="Run Kani formal verification on CrowbarOS crates.")
    parser.add_argument(
        "-p",
        "--package",
        action="append",
        dest="packages",
        default=[],
        help="Package to verify (repeatable). Defaults to all crates with #[kani::proof] harnesses.",
    )
    parser.add_argument(
        "--harness",
        action="append",
        dest="harnesses",
        default=[],
        help="Only run harnesses matching this filter (repeatable).",
    )
    parser.add_argument(
        "--timeout",
        type=int,
        default=DEFAULT_HARNESS_TIMEOUT,
        help=f"Per-harness timeout in seconds (default: {DEFAULT_HARNESS_TIMEOUT}).",
    )
    parser.add_argument(
        "--package-timeout",
        type=int,
        default=DEFAULT_PACKAGE_TIMEOUT,
        help=f"Overall timeout per package in seconds (default: {DEFAULT_PACKAGE_TIMEOUT}).",
    )
    parser.add_argument(
        "-j",
        "--jobs",
        type=int,
        default=None,
        help="Number of parallel Kani verification jobs (default: what base/capacity.py has room for).",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="List packages containing #[kani::proof] harnesses and exit.",
    )
    parser.add_argument(
        "--allow-version-mismatch",
        action="store_true",
        help="Allow running with a Kani version other than the pinned release.",
    )
    args = parser.parse_args(argv)

    discovered = discover_verified_packages(repo_root)
    if args.list:
        for pkg in sorted(discovered):
            print(pkg)
        return 0

    if args.timeout <= 0 or args.package_timeout <= 0:
        sys.stderr.write("error: timeout values must be positive integers\n")
        return 2

    if args.packages:
        all_pkgs = all_workspace_packages(repo_root)
        targets = []
        for pkg in args.packages:
            if pkg not in all_pkgs:
                sys.stderr.write(f"error: unknown workspace package: {pkg}\n")
                return 2
            targets.append((pkg, all_pkgs[pkg][1]))
    else:
        targets = sorted(discovered.items())
        if not targets:
            sys.stderr.write("error: no crates with #[kani::proof] harnesses found\n")
            return 1

    err = check_kani_available(allow_version_mismatch=args.allow_version_mismatch)
    if err:
        sys.stderr.write(f"error: {err}\n")
        return 1

    sys.path.insert(0, str(ROOT / "base"))
    import capacity

    results = []
    errors = []
    jobs = args.jobs or capacity.explicit_jobs([], os.environ)
    with capacity.reserve("proof", jobs=jobs, place=repo_root) as space:
        for pkg, manifest_rel in targets:
            ok, row, message = verify_package(
                repo_root,
                pkg,
                manifest_rel,
                harnesses=args.harnesses,
                harness_timeout=args.timeout,
                package_timeout=args.package_timeout,
                jobs=space.jobs,
                inherit=space.lock,
            )
            results.append(row)
            if not ok and message:
                errors.append(message)

    _write_step_summary(results)
    if errors:
        for message in errors:
            sys.stderr.write(f"error: {message}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
