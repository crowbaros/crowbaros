"""Check a privately staged Void player and offline Fjord pack for a Base image."""

from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile


MIB = 1024 * 1024
MANIFEST_LIMIT = 64 * 1024
LIMITS = {
    "fjord": 512 * MIB,
    "Fjord.pack": 96 * MIB,
    "pair.sha256": 256,
    "Fjord.json": MANIFEST_LIMIT + 1,
    "edition.json": 16 * 1024,
    "LICENSE": MIB,
    "THIRD-PARTY.txt": 16 * MIB,
    "COPYRIGHT-library.html": 16 * MIB,
    "Cargo.lock": 4 * MIB,
}


@contextmanager
def regular(path, limit):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"expected a regular file for {path.name}")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= limit:
            raise ValueError(f"invalid file or size for {path.name}")
        yield stream
        after = os.fstat(stream.fileno())
        if before.st_ctime_ns != after.st_ctime_ns or before.st_size != after.st_size:
            raise ValueError(f"{path.name} changed while reading")


def read(path, limit):
    with regular(path, limit) as stream:
        data = stream.read(limit + 1)
    if len(data) > limit or not data.strip():
        raise ValueError(f"invalid size or empty contents for {path.name}")
    return data


def metadata(data):
    value = json.loads(data.decode("utf-8"))
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return value


def check_record(record):
    def version(key):
        value = record.get(key)
        if not isinstance(value, str) or not re.fullmatch(r"[0-9]{1,3}\.[0-9]{1,3}", value):
            raise ValueError(f"invalid {key} version")
        return tuple(map(int, value.split(".")))

    if (not isinstance(record.get("revision"), str) or not re.fullmatch("[0-9a-f]{40}", record["revision"])
            or record.get("target") != "x86_64-unknown-linux-gnu"
            or record.get("void_root") != "CrowbarOS Base x86_64"
            or not isinstance(record.get("compiler"), str) or not record["compiler"].strip()
            or type(record.get("registry_packages")) is not int or record["registry_packages"] <= 0
            or version("required_glibc") > version("glibc")):
        raise ValueError("expected a compatible Void x86_64 build record")
    for name in ("fjord", "Fjord.pack", "Cargo.lock"):
        if not isinstance(record.get(name), str) or not re.fullmatch("[0-9a-f]{64}", record[name]):
            raise ValueError(f"invalid build record digest for {name}")


def check_pack(stream, manifest):
    header = stream.read(12)
    length = int.from_bytes(header[8:], "little")
    if header[:8] != b"FJORD01\n" or not 0 < length <= MANIFEST_LIMIT:
        raise ValueError("invalid Fjord pack header")
    embedded = stream.read(length)
    if (len(embedded) != length or metadata(embedded) != manifest
            or manifest.get("version") != 2 or manifest.get("id") != "murmuration.fjord"
            or type(manifest.get("pack_version")) is not int or manifest["pack_version"] != 1
            or manifest.get("required_capabilities") != ["fjord.v1"] or manifest.get("dependencies") != []):
        raise ValueError("Fjord.json must match the first offline Fjord edition in the pack")
    stream.seek(0)


def verify(folder, trusted=None):
    if not folder.is_absolute() or folder.is_symlink() or not folder.is_dir():
        raise ValueError("expected an absolute release directory")
    records = {name: read(folder / name, limit) for name, limit in LIMITS.items()
               if name not in ("fjord", "Fjord.pack")}
    record = metadata(records["edition.json"])
    check_record(record)
    if trusted is not None and trusted != record:
        raise ValueError("edition.json does not match the independent build record")
    expected = "".join(f"{record[name]}  {name}\n" for name in ("fjord", "Fjord.pack"))
    if records["pair.sha256"] != expected.encode("ascii"):
        raise ValueError("pair.sha256 must match the build record in player and pack order")
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in records.items()}
    for name in ("fjord", "Fjord.pack"):
        with regular(folder / name, LIMITS[name]) as stream:
            if name == "Fjord.pack":
                check_pack(stream, metadata(records["Fjord.json"]))
            hashes[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    for name in ("fjord", "Fjord.pack", "Cargo.lock"):
        if hashes[name] != record[name]:
            raise ValueError(f"{name} does not match the build record")
    return hashlib.sha256(json.dumps(hashes, sort_keys=True).encode()).hexdigest()


def prepare(pair, record):
    if pair is None and record is None:
        return "", ""
    if pair is None or record is None:
        raise ValueError("--murmuration-pair and --murmuration-record must be supplied together")
    source, external = Path(pair).expanduser(), Path(record).expanduser()
    if (not external.is_absolute() or external.resolve().is_relative_to(source.resolve())
            or external.samefile(source / "edition.json")):
        raise ValueError("the trusted build record must be a separate file outside the staged pair")
    trusted = metadata(read(external, LIMITS["edition.json"]))
    check_record(trusted)
    return str(source), verify(source, trusted)


def install(source, destination, expected):
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = Path(tempfile.mkdtemp(prefix="murmuration.", dir=destination.parent))
    try:
        for name, limit in LIMITS.items():
            target = temporary / name
            with regular(source / name, limit) as stream, target.open("xb") as output:
                shutil.copyfileobj(stream, output)
            target.chmod(0o755 if name == "fjord" else 0o644)
        if verify(temporary) != expected:
            raise ValueError("the staged release changed since preflight")
        temporary.chmod(0o755)
        os.replace(temporary, destination)
    except BaseException:
        shutil.rmtree(temporary, ignore_errors=True)
        raise


if __name__ == "__main__":
    try:
        install(Path(os.environ["MURMURATION_PAIR"]), Path(sys.argv[1]), os.environ["MURMURATION_DIGEST"])
    except (OSError, ValueError) as error:
        raise SystemExit(f"Murmuration pair refused: {error}") from error
