#!/usr/bin/env python3
"""Run a Lever suite test, including in a fresh checkout.

Usage: python3 lever/suite.py FILTER [--exact] [--ignored] [--nocapture]
Arguments go to the suite test program.
"""
import os
from pathlib import Path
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
    if folder := os.environ.get("CROWBAR_CAPACITY_DIR"):
        os.environ["CROWBAR_CAPACITY_DIR"] = str(Path(folder).absolute())
    os.chdir(capacity.ROOT)
    os.environ["CARGO_TARGET_DIR"] = os.environ["CARGO_BUILD_BUILD_DIR"] = str(capacity.ROOT / "target")
    return capacity.run_all(commands, "test", jobs=jobs, scratch_bytes=2 * capacity.GIB)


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
