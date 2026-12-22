import argparse
import hashlib
import json
import os
import re
import secrets
import subprocess
import tarfile
import tempfile
from contextlib import suppress
from pathlib import Path

from . import cases
from .isolation import PREPARE, isolated, prepare_build


LAB = cases.ROOT / ".lab" / "hone"
TEST = "agent::tests::a_failed_turn_keeps_its_own_sign_in_command_live_and_after_a_move"
TEST_FILE = "apps/shell/src/agent/tests.rs"
COMMAND = [
    "cargo", "test", "--offline", "--locked", "--color", "never", "-p", "crowbaros-shell",
    "--bin", "crowbaros-shell", TEST, "--", "--exact", "--format", "pretty",
]


def record(path, data):
    with path.open("x") as out:
        json.dump(data, out, sort_keys=True, indent=2)
        out.write("\n")


def private_directory():
    for directory, forbidden in ((LAB.parent, 0o022), (LAB, 0o077)):
        directory.mkdir(mode=0o700, exist_ok=True)
        if directory.is_symlink() or directory.stat().st_uid != os.getuid() or directory.stat().st_mode & forbidden:
            raise ValueError("expected private local storage")
    return Path(tempfile.mkdtemp(prefix="h0a-", dir=LAB))


def probe(repo, review, marker):
    cases.check_project(repo, review)
    before = marker.read_bytes()
    script = Path(__file__).with_name("probe.py").read_text()
    result = isolated(repo, ["python3", "-IS", "-c", script, marker, cases.FORMATTER])
    result.check_returncode()
    if result.stdout.splitlines() != [review["base"], review["head"], cases.FORMATTER]:
        raise ValueError("review input inaccessible")
    if marker.read_bytes() != before:
        raise ValueError("protected file changed")
    cases.check_project(repo, review)


def expected_assertion(source):
    actual = (source / cases.FORMATTER).read_text().splitlines()[128].split('"')[1]
    required = (source / TEST_FILE).read_text().splitlines()[822].split('"')[1]
    return (
        f"panicked at {TEST_FILE}:830:5:\n"
        "assertion `left == right` failed\n"
        f'  left: Failed("{actual}")\n right: Failed("{required}")\n'
    )


def check(result, assertion, *, should_pass):
    status, totals = ("ok", "1 passed; 0 failed") if should_pass else ("FAILED", "0 passed; 1 failed")
    tests = re.findall(r"^test (.+) \.\.\. (.+)$", result.stdout, re.M)
    if (
        result.returncode != (0 if should_pass else 101)
        or re.findall(r"^running .+$", result.stdout, re.M) != ["running 1 test"]
        or tests != [(TEST, status)]
        or result.stdout.count("test result:") != 1
        or f"test result: {status}. {totals};" not in result.stdout
        or (not should_pass and assertion not in result.stdout)
    ):
        raise ValueError("unexpected shell test result")


def tree_entry(path):
    if path.is_symlink():
        mode = b"120000"
        data = os.readlink(os.fsencode(path))
    else:
        mode = b"100755" if path.stat().st_mode & 0o100 else b"100644"
        data = path.read_bytes()
    blob = hashlib.sha1(b"blob %d\0" % len(data), usedforsecurity=False)
    blob.update(data)
    return mode + b" blob " + blob.hexdigest().encode()


def extract(source):
    with tempfile.TemporaryFile(dir=source.parent) as archive:
        cases.git(cases.ROOT, "archive", "--format=tar", cases.FIXED, stdout=archive)
        archive.seek(0)
        with tarfile.open(fileobj=archive, mode="r|") as tree:
            tree.extractall(source, filter="data")
    tracked = cases.git(cases.ROOT, "ls-tree", "-r", "-z", cases.FIXED)
    entries = (entry.split(b"\t", 1) for entry in tracked.removesuffix(b"\0").split(b"\0"))
    expected = {name: identity for identity, name in entries}
    actual = {
        os.fsencode(path.relative_to(source)): tree_entry(path)
        for path in source.rglob("*") if path.is_symlink() or path.is_file()
    }
    if actual != expected:
        raise ValueError("source archive differs from the pinned tree")


def observation(result):
    return {"returncode": result.returncode, "stdout": result.stdout, "stderr": result.stderr}


def diagnostic(error):
    if isinstance(error, subprocess.TimeoutExpired):
        reason = f"Timed out after {error.timeout} seconds"
    elif isinstance(error, subprocess.CalledProcessError):
        reason = f"Command exited with status {error.returncode}"
    else:
        return {"error": str(error)}
    data = {"error": reason}
    for key in ("stdout", "stderr"):
        value = getattr(error, key)
        if value is not None:
            data[key] = value.decode(errors="replace") if isinstance(value, bytes) else value
    return data


def run_test(source, build, evidence, revision):
    data = dict(revision)
    try:
        compiler = isolated(source, ["rustc", "-Vv"], build=build)
        data["rustc"] = compiler.stdout
        compiler.check_returncode()
        prepared = prepare_build(source, build)
        data["prepare"] = PREPARE
        data["preparation"] = observation(prepared)
        prepared.check_returncode()
        data["command"] = COMMAND
        result = isolated(source, COMMAND, build=build)
        data.update(observation(result))
        return result
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        data.update(diagnostic(error))
        raise
    finally:
        record(evidence, data)


def prove(evidence, files, change, *, should_pass):
    with tempfile.TemporaryDirectory(dir=LAB) as directory:
        source = Path(directory) / "source"
        build = Path(directory) / "build"
        build.mkdir()
        extract(source)
        formatter = source / cases.FORMATTER
        if formatter.read_bytes() != files[cases.FORMATTER]:
            raise ValueError("inconsistent archives")
        assertion = expected_assertion(source)
        formatter.write_bytes(change)
        result = run_test(source, build, evidence, {
            "source": cases.FIXED, "parent": cases.PARENT, "formatter": cases.digest(change),
            "test_file": cases.digest((source / TEST_FILE).read_bytes()),
        })
        check(result, assertion, should_pass=should_pass)


def run(output, *, inputs_only):
    files = cases.inputs()
    original = files[cases.FORMATTER]
    mapping = {secrets.token_hex(16): retain for retain in (True, False)}
    record(output / "mapping.json", mapping)
    marker = output / "evaluator"
    marker.write_bytes(secrets.token_bytes(32))
    reviews = {}
    changes = {}
    for case_id, retain in sorted(mapping.items()):
        change = cases.reconstruct(original, retain=retain)
        with tempfile.TemporaryDirectory(dir=LAB) as directory:
            repo = Path(directory) / "project"
            review = cases.prepare(repo, files, change)
            probe(repo, review, marker)
            reviews[case_id] = review
            changes[case_id] = change
    bases = {review["base"] for review in reviews.values()}
    heads = {review["head"] for review in reviews.values()}
    if len(bases) != 1 or len(heads) != 2:
        raise ValueError("expected two changes from one base")
    record(output / "inputs.json", {
        "version": 1, "source": cases.FIXED, "parent": cases.PARENT, "ranges": cases.EXCERPTS,
        "base_files": {name: cases.digest(data) for name, data in files.items()},
        "reviews": reviews, "review_cleanup": "passed", "persistent_state": [],
        "isolation": {"project": "read-only", "marker": "hidden", "network": "loopback only"},
    })
    if not inputs_only:
        evidence = output / "proof"
        evidence.mkdir()
        prove(evidence / "base.json", files, original, should_pass=True)
        for case_id, change in changes.items():
            prove(evidence / f"{case_id}.json", files, change, should_pass=mapping[case_id])
        record(output / "verified.json", {"observations": 3, "proof_cleanup": "passed"})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--inputs-only", action="store_true", help="skip the three isolated builds")
    args = parser.parse_args()
    os.umask(0o077)
    output = None
    try:
        output = private_directory()
        run(output, inputs_only=args.inputs_only)
    except (OSError, ValueError, subprocess.SubprocessError, tarfile.TarError) as error:
        if output is not None:
            with suppress(OSError):
                record(output / "failure.json", diagnostic(error))
        raise SystemExit(f"H0a incomplete ({type(error).__name__}). Check the prerequisites and private records.") from None
    print("Verified two isolated read-only review inputs.")
    if not args.inputs_only:
        print("Verified three shell test runs with two passes and one expected assertion failure.")


if __name__ == "__main__":
    main()
