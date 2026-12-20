#!/usr/bin/env python3
"""Install one verified Murmuration player and Fjord pack into a rootfs."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile


FILES = (
    "fjord",
    "Fjord.pack",
    "pair.sha256",
    "Fjord.json",
    "edition.json",
    "LICENSE",
    "THIRD-PARTY.txt",
    "COPYRIGHT-library.html",
    "Cargo.lock",
)
PIN = re.compile(r"[0-9a-f]{64}")


def regular(path):
    try:
        mode = path.lstat().st_mode
    except OSError:
        return False
    return stat.S_ISREG(mode) and not path.is_symlink()


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def verify(source):
    source = Path(source)
    if not source.is_absolute() or not source.is_dir() or source.is_symlink():
        raise ValueError("the Murmuration pair must be an absolute directory")
    if any(not regular(source / name) for name in FILES):
        raise ValueError("the Murmuration pair is missing a regular release file")
    lines = (source / "pair.sha256").read_text(encoding="ascii").splitlines()
    if len(lines) != 2:
        raise ValueError("pair.sha256 must contain exactly two pins")
    expected = []
    for line, name in zip(lines, ("fjord", "Fjord.pack")):
        fields = line.split("  ")
        if len(fields) != 2 or fields[1] != name or not PIN.fullmatch(fields[0]):
            raise ValueError("pair.sha256 has the wrong format or order")
        expected.append(fields[0])
    for name, wanted in zip(("fjord", "Fjord.pack"), expected):
        if digest(source / name) != wanted:
            raise ValueError(f"{name} does not match pair.sha256")
    try:
        manifest = json.loads((source / "Fjord.json").read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise ValueError(f"Fjord.json is not valid JSON: {error}") from error
    if (manifest.get("version"), manifest.get("id"), manifest.get("pack_version")) != (
        2,
        "murmuration.fjord",
        1,
    ):
        raise ValueError("Fjord.json is not the first offline Fjord edition")
    return source


def install(source, destination):
    source = verify(source)
    destination = Path(destination)
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = Path(tempfile.mkdtemp(prefix="murmuration.", dir=destination.parent))
    try:
        for name in FILES:
            target = temporary / name
            shutil.copyfile(source / name, target)
            target.chmod(0o755 if name == "fjord" else 0o644)
        temporary.chmod(0o755)
        os.replace(temporary, destination)
    except BaseException:
        shutil.rmtree(temporary, ignore_errors=True)
        raise


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: install-murmuration.py PAIR ROOT_DESTINATION")
    try:
        install(sys.argv[1], sys.argv[2])
    except (OSError, UnicodeError, ValueError) as error:
        raise SystemExit(f"murmuration pair refused: {error}") from error


if __name__ == "__main__":
    main()
