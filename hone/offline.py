import errno
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest


def offline():
    import pyseccomp as seccomp

    policy = seccomp.SyscallFilter(seccomp.ALLOW)
    for call in ("socket", "connect", "bind", "listen"):
        policy.add_rule(seccomp.ERRNO(errno.EPERM), call)
    policy.load()


def main():
    os.umask(0o077)
    os.environ.clear()
    os.environ["PATH"] = os.defpath
    runs = Path(__file__).resolve().parents[1]
    for name in (".lab", "hone", "runs"):
        runs /= name
        runs.mkdir(exist_ok=True)
        if runs.is_symlink() or runs.stat().st_uid != os.getuid() or runs.stat().st_mode & 0o022:
            raise PermissionError("Hone needs a private directory for evidence")
    with TemporaryDirectory(dir=runs.parent) as home:
        os.chdir(home)
        Path(".env").touch()
        os.environ.update(HOME=home, TMPDIR=home, GIT_CEILING_DIRECTORIES=str(runs.parent))
        offline()
        if sys.argv[1:] == ["--test"]:
            unittest.main(module="test_rescore", argv=sys.argv[:1])
        elif sys.argv[1:]:
            raise SystemExit("Usage: offline.py [--test]")
        else:
            from rescore import execute, rescore

            run = execute(runs)
            result = rescore(run)
            for sample in result.samples:
                first = sample.scores["behavior_v1"].explanation
                second = sample.scores["location_v2"].explanation
                print(f"{sample.id}  {first} → {second}")
            print(f"{len(result.samples)} reviews, no further invocations. Evidence in .lab/hone/runs/{run.name}/")


if __name__ == "__main__":
    main()
