#!/usr/bin/env python3
"""Run a Lever suite test, including in a fresh checkout.

Usage: python3 lever/suite.py FILTER [--exact] [--ignored] [--nocapture]
Arguments go to the suite test program.
"""
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "base"))

import capacity
import scratch


def main(args):
    if not args or "--help" in args or "-h" in args:
        print(__doc__.strip())
        return 0 if args else 2
    package = ["--locked", "--all-features", "-p", "crowbar-lever"]
    commands = [
        [sys.executable, "third_party/gpui/packaging/prepare-gpui.py"],
        ["cargo", "build", *package, "--profile", "test", "--examples", "--test", "suite"],
        ["cargo", "test", *package, "--test", "suite", "--", *args],
    ]
    jobs = capacity.explicit_jobs([], os.environ)
    with scratch.scratch(2 * capacity.GIB) as folder, capacity.reserve("test", jobs=jobs) as space:
        scratch.check_space(folder, 2 * capacity.GIB, 1000)
        env = scratch.run_environment(folder, space.environment())
        env["CARGO_TARGET_DIR"] = env["CARGO_BUILD_BUILD_DIR"] = str(capacity.ROOT / "target")
        for command in commands:
            result = subprocess.run(command, cwd=capacity.ROOT, env=env, pass_fds=space.lock)
            if result.returncode:
                return result.returncode if result.returncode > 0 else 128 - result.returncode
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except scratch.ScratchError as error:
        print(error, file=sys.stderr)
        sys.exit(capacity.GAVE_UP)
    except OSError as error:
        sys.exit(str(error))
    except KeyboardInterrupt:
        sys.exit(130)
