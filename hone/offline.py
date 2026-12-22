from contextlib import chdir, redirect_stderr, redirect_stdout
import errno
import os
from pathlib import Path
import sys
from tempfile import NamedTemporaryFile, TemporaryDirectory
import traceback
import unittest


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
            raise RuntimeError("Offline verification failed")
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


def main():
    if sys.argv[1:] not in ([], ["--test"]):
        raise SystemExit("Usage: offline.py [--test]")
    os.umask(0o077)
    os.environ.clear()
    os.environ["PATH"] = os.defpath
    runs = Path(__file__).resolve().parents[1]
    for name in (".lab", "hone", "runs"):
        runs /= name
        runs.mkdir(exist_ok=True)
        if runs.is_symlink() or runs.stat().st_uid != os.getuid() or runs.stat().st_mode & 0o022:
            raise PermissionError("Hone needs a private directory for evidence")
    with TemporaryDirectory(dir=runs.parent) as home, chdir(home):
        Path(".env").touch()
        os.environ.update(HOME=home, TMPDIR=home, GIT_CEILING_DIRECTORIES=str(runs.parent))
        with NamedTemporaryFile(mode="w", suffix=".log", dir=runs.parent, delete=False) as log:
            with redirect_stdout(log), redirect_stderr(log):
                try:
                    offline()
                    summary = verify(runs, sys.argv[1:] == ["--test"])
                except Exception:
                    traceback.print_exc()
                    raise SystemExit(f"Hone stopped. Private diagnostics in .lab/hone/{Path(log.name).name}") from None
        Path(log.name).unlink()
        print(summary)


if __name__ == "__main__":
    main()
