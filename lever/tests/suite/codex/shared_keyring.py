import os
from pathlib import Path
import subprocess
import sys

home = Path.cwd()
home.chmod(0o700)
control = home / "control"
control.mkdir(mode=0o700)
subprocess.run(
    ["/usr/bin/gnome-keyring-daemon", "--unlock", "--components=secrets", "--control-directory", control],
    input=b"fixture-only",
    stdout=subprocess.DEVNULL,
    check=True,
    timeout=10,
)
print(os.environ["DBUS_SESSION_BUS_ADDRESS"], flush=True)
sys.stdin.read()
