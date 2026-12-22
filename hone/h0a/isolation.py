import os
import shutil
import subprocess
from pathlib import Path


def registry(part):
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    path, = (cargo_home / "registry" / part).glob("index.crates.io-*")
    return path


def prepare_gpui(project, build):
    cache = build / "cache/crowbaros/gpui"
    cache.mkdir(parents=True)
    for name in ("gpui-pre", "gpui-pre-linux", "gpui-pre-wgpu"):
        shutil.copyfile(registry("cache") / f"{name}-0.3.15.crate", cache / f"{name}-0.3.15.crate")
    gpui = project / "third_party/gpui"
    shutil.copytree(gpui, build / "gpui")
    result = isolated(project, ["python3", "/build/gpui/packaging/prepare-gpui.py"], build=build)
    result.check_returncode()
    (build / "gpui/gpui-source").rename(gpui / "gpui-source")


def isolated(project, command, *, build=None):
    args = [
        "bwrap", "--unshare-all", "--unshare-user", "--disable-userns",
        "--die-with-parent", "--new-session", "--cap-drop", "ALL", "--clearenv",
        "--hostname", "local", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/home",
        "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
        "--symlink", "usr/bin", "/bin", "--ro-bind", project, "/project", "--chdir", "/project",
    ]
    if Path("/usr/lib64").exists():
        args.extend(["--ro-bind", "/usr/lib64", "/usr/lib64", "--symlink", "usr/lib64", "/lib64"])
    env = {"HOME": "/home", "PATH": "/usr/bin", "LANG": "C.UTF-8"}
    if build is None:
        for tool in ("/usr/bin/git", "/usr/bin/python3"):
            args.extend(["--ro-bind", tool, tool])
    else:
        rustc = subprocess.check_output(["rustup", "which", "rustc"], stderr=subprocess.PIPE)
        toolchain = Path(os.fsdecode(rustc).strip()).parents[1]
        args.extend(["--proc", "/proc", "--ro-bind", toolchain, "/rust", "--bind", build, "/build"])
        for path in ("/usr/bin", "/usr/include", "/usr/share"):
            args.extend(["--ro-bind", path, path])
        for part in ("cache", "index"):
            path = registry(part)
            args.extend(["--ro-bind", path, f"/build/cargo/registry/{part}/{path.name}"])
        env.update(
            PATH="/rust/bin:/usr/bin", XDG_CACHE_HOME="/build/cache",
            CARGO_HOME="/build/cargo", CARGO_NET_OFFLINE="true",
            CARGO_TARGET_DIR="/build/target", CARGO_BUILD_BUILD_DIR="/build/target",
            CARGO_BUILD_JOBS="2", CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0",
            RUST_TEST_THREADS="1",
        )
    for name, value in env.items():
        args.extend(["--setenv", name, value])
    return subprocess.run(
        [*args, "--remount-ro", "/", "--", *command],
        env={"PATH": os.defpath}, stdin=subprocess.DEVNULL, capture_output=True, text=True,
        timeout=1800 if build else 30,
    )
