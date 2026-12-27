# SPDX-License-Identifier: MIT
"""The private Kani installation for CrowbarOS developer machines."""
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

import capacity
import image
import rootfs

if (workflows := str(rootfs.ROOT / ".github/workflows")) not in sys.path:
    sys.path.insert(0, workflows)

from verify import (
    KANI_LINUX_X86_64_SHA256,
    KANI_LINUX_X86_64_URL,
    KANI_TOOLCHAIN,
    KANI_VERSION,
    check_kani_available,
)

NIGHTLY_URL = (
    f"https://static.rust-lang.org/dist/{KANI_TOOLCHAIN.removeprefix('nightly-')}/"
    "rust-nightly-x86_64-unknown-linux-gnu.tar.xz"
)
NIGHTLY_SHA256 = "5f4f6ace67a5ae8bf312753cbcc24b69439b1fa19b0cffb52cb04ad851bff6d5"
PROXY_NAME = f"kani-verifier-{KANI_VERSION}"
PROXY_URL = f"https://static.crates.io/crates/kani-verifier/{PROXY_NAME}.crate"
PROXY_SHA256 = "842fabd2ba8b13babab862e21fef2946b581d493f23062d5ce86266630f1d1ae"


def complete(folder, nightly):
    release = folder / f"kani-{KANI_VERSION}"
    return (
        all(os.access(folder / "bin" / tool, os.X_OK) for tool in ("cargo-kani", "kani"))
        and all(os.access(release / "bin" / tool, os.X_OK) for tool in ("kani-driver", "kani-compiler", "cbmc"))
        and (folder / "toolchain").resolve() == nightly
        and (release / "toolchain").resolve() == nightly
        and (release / "rust-toolchain-version").is_file()
        and (release / "rust-toolchain-version").read_text().strip() == f"{KANI_TOOLCHAIN}-x86_64-unknown-linux-gnu"
    )


def install(stable):
    nightly = image.pinned_rust(NIGHTLY_URL, NIGHTLY_SHA256).resolve()
    target = rootfs.CACHE / f"kani-{KANI_VERSION}-{KANI_LINUX_X86_64_SHA256}-{PROXY_SHA256}"
    if complete(target, nightly):
        return target
    bundle = rootfs.pinned_file(KANI_LINUX_X86_64_URL, KANI_LINUX_X86_64_SHA256)
    proxy = rootfs.pinned_file(PROXY_URL, PROXY_SHA256)
    with tempfile.TemporaryDirectory(prefix="kani.", dir=rootfs.CACHE) as work:
        work = Path(work)
        with tarfile.open(proxy) as archive:
            archive.extractall(work, filter="data")
        stage = work / "install"
        env = dict(os.environ, PATH=f"{stable / 'bin'}:{stage / 'bin'}:{os.environ['PATH']}",
                   CARGO_HOME=str(work / "cargo"), CARGO_TARGET_DIR=str(work / "build"),
                   KANI_HOME=str(stage))
        rootfs.run(*capacity.command("build", stable / "bin/cargo", "install", "--locked", "--no-track",
                                     "--path", work / PROXY_NAME, "--root", stage), cwd=work, env=env)
        rootfs.run(stage / "bin/cargo-kani", "setup", "--use-local-bundle", bundle,
                   "--use-local-toolchain", nightly, cwd=work, env=dict(env, TAR_OPTIONS="--no-same-owner"))
        (stage / "toolchain").symlink_to(f"kani-{KANI_VERSION}/toolchain")
        if not complete(stage, nightly):
            raise SystemExit("Kani setup did not install the pinned release and toolchain. Run setup kani again.")
        if target.exists():
            if complete(target, nightly):
                return target
            target.rename(work / "incomplete")
        try:
            stage.rename(target)
        except OSError:
            if not complete(target, nightly):
                raise
    return target


def check_tools(stable):
    def version(command, path):
        try:
            run = subprocess.run([*command, "--version"], env=dict(os.environ, PATH=path),
                                 capture_output=True, text=True, timeout=30, check=True)
        except (OSError, subprocess.SubprocessError) as error:
            raise SystemExit(f"Could not check {' '.join(command)}. Put ~/.local/bin first on PATH. {error}") from error
        return run.stdout.strip()

    cargo_bin = str(Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "bin")
    paths = os.environ["PATH"].split(os.pathsep)
    without = os.pathsep.join(p for p in paths if p != cargo_bin)
    with_cargo = os.environ["PATH"] if cargo_bin in paths else f"{without}:{cargo_bin}"
    for tool, command in (("cargo", ["cargo"]), ("rustfmt", ["cargo", "fmt"]), ("cargo-clippy", ["cargo", "clippy"])):
        pinned = version([str(stable / "bin" / tool)], f"{stable / 'bin'}:{without}")
        for path in (without, with_cargo):
            found = version(command, path)
            if not pinned or found != pinned:
                raise SystemExit(f"Expected {pinned}, found {found}. Put ~/.local/bin first on PATH.")
        print(f"{' '.join(command)} checked with and without {cargo_bin} on PATH")
    if error := check_kani_available():
        raise SystemExit(error)
    print(f"Kani {KANI_VERSION} ready with {KANI_TOOLCHAIN}")
