import os
import shutil
import subprocess
import tomllib
from pathlib import Path


PREPARE = ["python3", "/build/gpui/packaging/prepare-gpui.py"]


def registry(part):
    cargo_home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    paths = list((cargo_home / "registry" / part).glob("index.crates.io-*"))
    if len(paths) != 1:
        raise ValueError(f"Expected one crates.io directory under registry/{part}, found {len(paths)}")
    return paths[0]


def prepare_build(project, build):
    index, crates = registry("index"), registry("cache")
    target = build / "cargo/registry"
    packages = tomllib.loads((project / "Cargo.lock").read_text())["package"]
    paths = {index / "config.json"}
    for package in packages:
        if "source" not in package:
            continue
        name = package["name"].lower()
        prefix = {1: "1", 2: "2", 3: "3/" + name[0]}.get(len(name), name[:2] + "/" + name[2:4])
        entry = index / ".cache" / prefix / name
        archive = crates / f'{package["name"]}-{package["version"]}.crate'
        paths.update(path for path in (entry, archive) if path.is_file())
    for path in paths:
        destination = target / path.relative_to(index.parent.parent)
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, destination)
    cache = build / "cache/crowbaros/gpui"
    cache.mkdir(parents=True)
    home = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    for name in ("gpui-pre", "gpui-pre-linux", "gpui-pre-wgpu"):
        archive = home / "crowbaros/gpui" / f"{name}-0.3.15.crate"
        shutil.copyfile(archive if archive.is_file() else crates / archive.name, cache / archive.name)
    gpui = project / "third_party/gpui"
    shutil.copytree(gpui, build / "gpui")
    result = isolated(project, PREPARE, build=build)
    if result.returncode == 0:
        (build / "gpui/gpui-source").rename(gpui / "gpui-source")
    return result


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
