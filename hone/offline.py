from contextlib import chdir, redirect_stderr, redirect_stdout
import errno
import os
from pathlib import Path
import sys
from tempfile import NamedTemporaryFile, TemporaryDirectory
import traceback
import unittest


class VerificationFailed(RuntimeError):
    pass


def offline():
    import pyseccomp as seccomp

    policy = seccomp.SyscallFilter(seccomp.ALLOW)
    for call in ("socket", "connect", "bind", "listen"):
        policy.add_rule(seccomp.ERRNO(errno.EPERM), call)
    policy.load()


def verify(runs, tests):
    if tests:
        result = unittest.main(module="test_rescore", argv=sys.argv[:1], exit=False).result
        if not result.testsRun or result.skipped or not result.wasSuccessful():
            problems = result.failures + result.errors + result.skipped
            names = {case.id().partition(" ")[0].rsplit(".", 1)[-1] for case, _ in problems}
            checks = sorted(name for name in names if name.startswith("test_") and name.isidentifier())
            raise VerificationFailed(", ".join(checks) or "Offline verification failed")
        return f"{result.testsRun} offline checks passed."

    from rescore import execute, rescore

    run = execute(runs)
    result = rescore(run)
    lines = []
    for sample in result.samples:
        first = sample.scores["behavior_v1"].explanation
        second = sample.scores["location_v2"].explanation
        lines.append(f"{sample.id}  {first} → {second}")
    lines.append(f"{len(result.samples)} reviews, no further invocations. Evidence in .lab/hone/runs/{run.name}/")
    return "\n".join(lines)


def private_runs(runs):
    for name in (".lab", "hone", "runs"):
        runs /= name
        runs.mkdir(mode=0o700, exist_ok=True)
        forbidden = 0o022 if name == ".lab" else 0o077
        if runs.is_symlink() or runs.stat().st_uid != os.getuid() or runs.stat().st_mode & forbidden:
            raise PermissionError("Hone needs a private directory for evidence")
    return runs


def main():
    if sys.argv[1:] not in ([], ["--test"]):
        raise SystemExit("Usage: offline.py [--test]")
    os.umask(0o077)
    os.environ.clear()
    os.environ["PATH"] = os.defpath
    runs = private_runs(Path(__file__).resolve().parents[1])
    with TemporaryDirectory(dir=runs.parent) as home, chdir(home):
        Path(".env").touch()
        os.environ.update(HOME=home, TMPDIR=home, GIT_CEILING_DIRECTORIES=str(runs.parent))
        with NamedTemporaryFile(mode="w", suffix=".log", dir=runs.parent, delete=False) as log:
            with redirect_stdout(log), redirect_stderr(log):
                try:
                    offline()
                    summary = verify(runs, sys.argv[1:] == ["--test"])
                except Exception as error:
                    traceback.print_exc()
                    reason = str(error) if isinstance(error, VerificationFailed) else type(error).__name__
                    raise SystemExit(
                        f"Hone stopped ({reason}). Private diagnostics in .lab/hone/{Path(log.name).name}"
                    ) from None
        Path(log.name).unlink()
        print(summary)


if __name__ == "__main__":
    main()
