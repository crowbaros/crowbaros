# SPDX-License-Identifier: MIT

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[4]
TIMEOUT = 60
PEERS = {
    "launcher": ("crowbar-launcher", "trials::connections::appearance_journey_launcher"),
    "drawer": ("crowbaros-shell", "drawer::render::tests::spelling::desktop"),
    "screenshot": ("crowbaros-shell", "screenshot::tests::spelling::desktop"),
    "editor": ("crowbaros-editor", "spelling::field::tests::desktop"),
    "settings": ("crowbaros-studio-settings", "tree_tests::device_pages::spelling_desktop"),
}
FILES = {
    "en_US.aff": b"SET UTF-8\n",
    "en_US.dic": b"5\nthe\ninstallation\nnotes\nin\nreview\n",
    "crowbaros.txt": b"CrowbarOS\n",
}


def binaries(interface):
    command = ["cargo", "test", "--locked", "--all-features", "--no-run", "--message-format=json-render-diagnostics"]
    packages = {package for package, _ in PEERS.values()}
    for package in sorted(packages.union(interface)):
        command.extend(["-p", package])
    for package in sorted(packages):
        command.extend(["--bin", package])
    result = {}
    for line in subprocess.check_output(command, cwd=ROOT).splitlines():
        item = json.loads(line)
        if item.get("executable") and item["target"]["kind"] == ["bin"]:
            result[item["target"]["name"]] = item["executable"]
    return result


@contextmanager
def peer(programs, listener, root, role, stage):
    program, test = PEERS[role]
    home = root / "home"
    env = {
        "HOME": str(home),
        "PATH": os.defpath,
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_RUNTIME_DIR": str(root),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root}/absent",
    }
    args = [programs[program], "--ignored", "--exact", test, "--nocapture"]
    with subprocess.Popen(args, cwd=root, env=env, stdout=subprocess.DEVNULL) as child:
        try:
            connection, _ = listener.accept()
            with connection, connection.makefile("rwb", buffering=0) as stream:
                connection.settimeout(TIMEOUT)
                if role == "launcher":
                    if stream.readline() != b"ready\n":
                        raise RuntimeError("Launcher did not become ready")
                else:
                    stream.write(stage)
                yield stream
                if role == "launcher":
                    if child.poll() is not None:
                        raise RuntimeError("Launcher stopped before the apps")
                elif child.wait(timeout=TIMEOUT) != 0:
                    raise RuntimeError(f"{role} failed during stage {stage.decode()}")
        finally:
            if child.poll() is None:
                child.kill()


def meet(peers, step, proceed=None):
    for role, stream in peers.items():
        if stream.readline() != step + b"\n":
            raise RuntimeError(f"{role} did not reach {step.decode()}")
    if proceed:
        proceed()
    for stream in peers.values():
        stream.write(b"+")


def check(programs, listener, root):
    listener.bind(str(root / "driver"))
    listener.settimeout(TIMEOUT)
    listener.listen()
    folder = root / "home/.config/crowbaros"
    folder.mkdir(parents=True)
    lock = folder / "spelling.lock"
    saved = folder / "spelling.json"
    data = root / "dictionary"
    data.mkdir()
    sums = ""
    for name, content in FILES.items():
        (data / name).write_bytes(content)
        sums += f"{hashlib.sha256(content).hexdigest()}  {name}\n"
    (data / "SHA256SUMS").write_text(sums)
    words = data / "en_US.dic"

    def retry():
        if saved.exists():
            raise RuntimeError("Failed word save created a settings file")
        lock.rmdir()

    lock.mkdir()
    for stage in [b"A", b"R", b"F"]:
        for endpoint in ["person", "shell"]:
            (root / endpoint).unlink(missing_ok=True)
        with ExitStack() as stack:
            stack.enter_context(peer(programs, listener, root, "launcher", stage))
            roles = ["drawer", "editor", "settings"]
            if stage != b"R":
                roles.append("screenshot")
            peers = {role: stack.enter_context(peer(programs, listener, root, role, stage)) for role in roles}
            if stage == b"A":
                meet(peers, b"retry", retry)
            elif stage == b"R":
                meet(peers, b"remove")
                meet(peers, b"paste")
                meet(peers, b"disabled")
            else:
                meet(peers, b"corrupt", lambda: words.write_bytes(b"damaged\n"))
                meet(peers, b"repair", lambda: words.write_bytes(FILES[words.name]))
        if stage == b"A":
            if saved.stat().st_mode & 0o777 != 0o600:
                raise RuntimeError("Settings file is not private")
            print("Fresh offline profile, failed write, retry and keyboard correction in Editor passed.")
        elif stage == b"R":
            words.unlink()
            print("Restart, removal in Editor, drawer update and disabling during both pastes passed.")
        else:
            print("Restart after removal, missing and corrupt data, sending, saving, PNG output and recovery passed.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--interface-packages", nargs="*", default=[])
    programs = binaries(parser.parse_args().interface_packages)
    with tempfile.TemporaryDirectory() as temp, socket.socket(socket.AF_UNIX) as listener:
        check(programs, listener, Path(temp).resolve())


if __name__ == "__main__":
    main()
