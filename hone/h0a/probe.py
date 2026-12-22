import errno
import socket
import subprocess
import sys
from pathlib import Path


def denied(path, mode, reason):
    try:
        with Path(path).open(mode):
            raise RuntimeError("unexpected access")
    except OSError as error:
        if error.errno != reason:
            raise


def main(marker, source):
    if any(Path.home().iterdir()):
        raise RuntimeError("unexpected home contents")
    if {name for _, name in socket.if_nameindex()} != {"lo"}:
        raise RuntimeError("unexpected network interface")
    if not Path(source).read_bytes():
        raise RuntimeError("empty source")
    denied(marker, "rb", errno.ENOENT)
    denied(marker, "r+b", errno.ENOENT)
    denied(source, "r+b", errno.EROFS)
    denied(".git/HEAD", "r+b", errno.EROFS)
    denied("new-file", "xb", errno.EROFS)
    subprocess.run(["git", "rev-parse", "HEAD^", "HEAD"], check=True)
    subprocess.run(["git", "diff", "--name-only", "HEAD^", "HEAD"], check=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
