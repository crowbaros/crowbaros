#!/usr/bin/env python3
"""Make our copies of GPUI and zbus from verified crates.io sources and our patches.

Each crate is downloaded once, checked against its SHA-256, unpacked
side by side under `gpui-source`, and the patches are applied in order with
no fuzz. See patches/README.md.

A source already prepared from the same crates and the same patches is left
as it is. Cargo rebuilds a path crate whose files are newer than its last
build, so writing the same source again would rebuild GPUI for nothing. A
source that differs from what the script made, as when someone has edited
it, is made again."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
VERSION = "0.3.15"
COMPONENT_VERSION = "0.12.0"
ZBUS_VERSION = "5.19.0"
CRATES = [
    ("gpui-pre", VERSION, "gpui", "933811cd383807da1024c6804f7edc070075d2459c36b2f6981e159f11407086"),
    ("gpui-pre-linux", VERSION, "gpui_linux", "e91cb845a791ee8ce6b8b150eb2214eda5ccbf23b84367cc366422e2269754cb"),
    ("gpui-pre-wgpu", VERSION, "gpui_wgpu", "84c135df80a9c3d2b359653561b47c2ff07658bfab0f87ca68ef2ee3ce44b696"),
    ("gpui-base", COMPONENT_VERSION, "gpui_base", "0296d93e971b951da67b429d718f38aee2779e14d0dd400fe40ee52e69475d90"),
    ("gpui-component", COMPONENT_VERSION, "gpui_component", "c69c8be4a5f947c555bbd89867529d54166f644831898c27bfe561207633a5c7"),
    ("zbus", ZBUS_VERSION, "zbus", "5db4be7c075cb421e4b7ee645541604239bd243ba7c357511f4ff3a74b555907"),
]
# Applied in order from `gpui-source`; see patches/README.md.
PATCHES = [
    "gpui-pre-0.3.15-optional-axis-source.patch",
    "gpui-pre-0.3.15-run-backgrounds.patch",
    "gpui-pre-0.3.15-emoji-families.patch",
    "gpui-pre-0.3.15-layer-shell-stretch.patch",
    "gpui-pre-0.3.15-image-clipboard.patch",
    "gpui-pre-0.3.15-file-clipboard.patch",
    "gpui-pre-0.3.15-server-decorations.patch",
    "gpui-pre-0.3.15-a11y-tree.patch",
    "gpui-pre-0.3.15-a11y-scroll-clip.patch",
    "gpui-pre-0.3.15-pointer-leave.patch",
    "gpui-pre-0.3.15-layer-shell-map.patch",
    "gpui-pre-0.3.15-display-size.patch",
    "gpui-pre-0.3.15-layer-pixels.patch",
    "gpui-pre-0.3.15-wayland-parent.patch",
    "gpui-pre-0.3.15-app-tree.patch",
    "gpui-pre-0.3.15-layer-margin.patch",
    "gpui-pre-0.3.15-presentations.patch",
    "gpui-pre-0.3.15-protocol-error.patch",
    "gpui-pre-0.3.15-fonts-again.patch",
    "gpui-pre-0.3.15-portal-keyring.patch",
    "gpui-pre-0.3.15-layer-keyboard.patch",
    "gpui-component-0.12.0-named-inputs.patch",
    "zbus-5.19.0-header-extensions.patch",
]
MARKER = ".crowbaros-generated"


def url(name, version):
    return f"https://static.crates.io/crates/{name}/{name}-{version}.crate"


def recipe(root, crates, patches):
    """What a prepared source is made from: each archive, then each patch by its content."""
    lines = [f"{name} {version} {directory} {sha}" for name, version, directory, sha in crates]
    for patch in patches:
        lines.append(f"{patch} {hashlib.sha256((root / 'patches' / patch).read_bytes()).hexdigest()}")
    return "\n".join(lines) + "\n"


def tree(directory):
    """A digest of every file under `directory` but the marker: its path, its kind, and its bytes."""
    digest = hashlib.sha256()
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory).as_posix()
        if relative == MARKER:
            continue
        if path.is_symlink():
            digest.update(f"link {relative} {path.readlink()}\0".encode())
        elif path.is_file():
            digest.update(f"file {relative} {path.stat().st_mode & 0o111:o}\0".encode())
            digest.update(hashlib.sha256(path.read_bytes()).digest())
        else:
            digest.update(f"dir {relative}\0".encode())
    return f"tree {digest.hexdigest()}\n"


def archive_cache(root):
    """Where downloaded .crate archives live.

    The real checkout shares `$XDG_CACHE_HOME/crowbaros/gpui` across checkouts
    and worktrees so a new worktree never downloads crates.io again. Tests that
    pass a temporary `root` keep using `root/.upstream-cache`.
    """
    if root == ROOT:
        xdg = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
        return xdg / "crowbaros/gpui"
    return root / ".upstream-cache"


def archive(root, name, sha, version):
    """The crate's archive in the cache, downloaded once and checked every time.

    A download is written to a file of its own and kept only once it matches,
    so one that stops partway is never kept. A kept archive that no longer
    matches is removed, so the next run downloads it again."""
    cache = archive_cache(root)
    cache.mkdir(parents=True, exist_ok=True)
    kept = cache / f"{name}-{version}.crate"
    # Reuse a previously cached copy in the checkout's legacy .upstream-cache if present.
    legacy = root / ".upstream-cache" / f"{name}-{version}.crate"
    if not kept.exists() and legacy != kept and legacy.exists():
        if hashlib.sha256(legacy.read_bytes()).hexdigest() == sha:
            shutil.copyfile(legacy, kept)
    if not kept.exists():
        with urllib.request.urlopen(url(name, version), timeout=60) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != sha:
            raise SystemExit(f"{name} {version}: the download did not match its checksum")
        handle, part = tempfile.mkstemp(prefix=kept.name + ".", dir=cache)
        try:
            with os.fdopen(handle, "wb") as out:
                out.write(data)
            Path(part).replace(kept)
        finally:
            Path(part).unlink(missing_ok=True)
    if hashlib.sha256(kept.read_bytes()).hexdigest() != sha:
        kept.unlink()
        raise SystemExit(f"{name} {version}: the kept archive did not match its checksum; it was removed")
    return kept


def prepare(root=ROOT, crates=CRATES, patches=PATCHES):
    """Make `root`/gpui-source, and say whether it had to be made again."""
    archives = [(archive(root, name, sha, version), f"{name}-{version}", directory)
                for name, version, directory, sha in crates]
    destination = root / "gpui-source"
    marker = destination / MARKER
    if destination.exists() and not marker.exists():
        raise SystemExit("Refusing to replace an unrecognized GPUI source directory")
    wanted = recipe(root, crates, patches)
    if marker.exists() and marker.read_text() == wanted + tree(destination):
        return False
    with tempfile.TemporaryDirectory(dir=root) as temp:
        made = Path(temp) / "gpui-source"
        made.mkdir()
        for kept, archive_root, directory in archives:
            with tarfile.open(kept) as tar:
                tar.extractall(temp, filter="data")
            (Path(temp) / archive_root).rename(made / directory)
        for patch in patches:
            subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-d", str(made),
                            "-i", str(root / "patches" / patch)], check=True)
        (made / MARKER).write_text(wanted + tree(made))
        if destination.exists():
            shutil.rmtree(destination)
        made.rename(destination)
    return True


if __name__ == "__main__":
    if prepare():
        print(f"Prepared GPUI {VERSION} and zbus {ZBUS_VERSION} with our {len(PATCHES)} patches")
    else:
        print(f"GPUI {VERSION} and zbus {ZBUS_VERSION} are already prepared from these patches")
