# SPDX-License-Identifier: MIT

import argparse
import hashlib
import json
import os
from contextlib import contextmanager
from pathlib import Path
import resource
import signal
import socket
import struct
import subprocess
import tempfile
import time
import zlib


ROOT = Path(__file__).resolve().parents[5]
PEERS = {
    "launcher": ("crowbar-launcher", "trials::connections"),
    "shell": ("crowbaros-shell", "theme_catalog::tests"),
    "settings": ("crowbaros-studio-settings", "tree_tests::tests"),
    "viewer": ("crowbaros-viewer", "tests"),
    "editor": ("crowbar-launcher", "trials::connections"),
}
COMMANDS = {"crowbar-cli": "crowbar", "crowbaros-theme-studio": "crowbaros-theme-studio"}
MAX_CATALOG_BYTES = 4 * 1024 * 1024
MAX_ACTION_OUTPUT_BYTES = 256 * 1024
INTERFACE = {"family": "inter", "size": "large", "weight": "regular"}
MONOSPACE = {"family": "jetbrains-mono", "size": "medium", "weight": "semibold"}


ICONS = {"treatment": "duotone", "folder": "gold"}


def icons(theme):
    adjustment = ICONS if theme == "harbor" else {"treatment": None, "folder": None}
    return {"locked": ICONS, "adjustment": adjustment}


def cursor(theme):
    local = {"family": "solid", "size": 40} if theme == "harbor" else {"family": None, "size": None}
    return {"locked": {"family": None, "size": 40}, "adjustment": local}


def typography(theme):
    return {
        "locked": {"interface": INTERFACE, "monospace": None},
        "adjustment": {
            "interface": INTERFACE if theme == "harbor" else None,
            "monospace": MONOSPACE if theme == "harbor" else None,
        },
    }


def binaries(interface):
    result = {}
    peers = {name: name for name, _ in PEERS.values()}
    for command, targets in [
        (["test", "--no-run", "--all-features"], peers),
        (["build", "--profile", "test", "--no-default-features"], COMMANDS),
    ]:
        args = ["cargo", *command, "--locked", "--message-format=json-render-diagnostics"]
        for package in sorted(set(interface).union(targets)):
            args.extend(["-p", package])
        for name in sorted(targets.values()):
            args.extend(["--bin", name])
        for line in subprocess.check_output(args, cwd=ROOT).splitlines():
            item = json.loads(line)
            if item.get("executable") and item["target"]["kind"] == ["bin"]:
                result[item["target"]["name"]] = item["executable"]
    return result


def picture(path, red, green, blue):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 3, 2, 8, 2, 0, 0, 0)
    rows = (b"\0" + bytes([red, green, blue]) * 3) * 2
    png = chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + png)
    return hashlib.sha256(bytes([blue, green, red, 255]) * 6).hexdigest()


def inventory(root):
    def stamp(path):
        info = path.stat()
        digest = hashlib.sha256(path.read_bytes()).digest() if path.is_file() else None
        return info.st_mode, info.st_mtime_ns, digest

    return {p.relative_to(root): stamp(p) for p in root.rglob("*")}


class Account:
    def __init__(self, root, programs, listener):
        self.root = root
        self.programs = programs
        self.listener = listener
        self.connected = set()
        self.home = root / "home"
        self.config = self.home / ".config"
        self.config.mkdir(parents=True)
        self.env = {
            "HOME": str(self.home),
            "PATH": os.defpath,
            "XDG_CONFIG_HOME": str(self.config),
            "XDG_RUNTIME_DIR": str(root),
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root}/absent",
            "CROWBAR_LAUNCH_SOCKET": str(root / "person"),
        }
        listener.bind(str(root / "driver"))
        listener.settimeout(15)
        listener.listen()

    def run(self, program, *args, data=None, error=None):
        env = self.env.copy()
        if data is not None:
            env["CROWBAR_THREAD_ID"] = "appearance-fixture"
        result = subprocess.run(
            [self.programs[program], *args], cwd=self.root, env=env, timeout=35,
            capture_output=True, input=data, text=True,
        )
        if error:
            assert result.returncode != 0 and json.loads(result.stderr)["error"]["kind"] == error
        else:
            assert result.returncode == 0, result.stderr
        return result.stdout

    def cli(self, *args):
        return json.loads(self.run("crowbar", *args, "--json"))

    @contextmanager
    def peer(self, role):
        program, module = PEERS[role]
        name = f"{module}::appearance_journey_{role}"
        args = [self.programs[program], "--ignored", "--exact", name, "--nocapture"]
        with subprocess.Popen(args, cwd=self.root, env=self.env, stdout=subprocess.DEVNULL) as child:
            try:
                connection, _ = self.listener.accept()
                self.connected.add(role)
                with connection, connection.makefile("rwb", buffering=0) as stream:
                    connection.settimeout(15 if role == "shell" else 35)
                    yield stream
                    if role in ("settings", "viewer"):
                        assert child.wait(timeout=15) == 0
                    else:
                        assert child.poll() is None
                        child.kill()
                        assert child.wait(timeout=15) == -signal.SIGKILL
            finally:
                if child.poll() is None:
                    child.kill()

    @contextmanager
    def desktop(self):
        for name in ["shell", "person"]:
            (self.root / name).unlink(missing_ok=True)
        with self.peer("launcher") as launcher:
            assert launcher.readline() == b"ready\n"
            with self.peer("shell") as shell:
                yield shell

    def create_theme(self):
        picture(self.root / "harbor-east.png", 21, 185, 107)
        self.west = picture(self.root / "harbor-west.png", 191, 90, 130)
        args = ["--extract", "harbor-east.png", "Harbor", "dark", "harbor-west.png"]
        assert self.run("crowbaros-theme-studio", *args).strip() == "Saved harbor"
        theme = self.config / "crowbaros/themes/harbor/theme.json"
        self.colors = json.loads(theme.read_text())["colors"]
        assert self.cli("appearance", "get")["revision"] == 0
        print("Theme Studio saved Harbor with two pictures before the first appearance revision.")

    def interrupt_first_save(self):
        def limit_writer():
            signal.signal(signal.SIGXFSZ, signal.SIG_DFL)
            resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
            resource.setrlimit(resource.RLIMIT_FSIZE, (128, 128))

        writer = subprocess.run(
            [self.programs["crowbar"], "theme", "apply", "harbor", "harbor-west.png", "--json"],
            cwd=self.root, env=self.env, capture_output=True, timeout=15, preexec_fn=limit_writer,
        )
        assert writer.returncode == -signal.SIGXFSZ
        folder = self.config / "crowbaros"
        assert not (folder / "appearance").exists()
        assert any(p.stat().st_size == 128 for p in folder.glob(".appearance-*/*"))
        assert self.cli("appearance", "history")["entries"] == []
        print("The first writer stopped inside its private staging directory. No history was published.")

    def editing(self, shell, revision, committed):
        for _ in range(64):
            desktop = json.loads(shell.readline())
            assert desktop["revision"] == revision - 1 and desktop["trial"], desktop
            active = desktop["active"]
            if active["theme_id"] == "harbor" and active.get("cursor") == cursor("harbor"):
                break
        else:
            raise AssertionError("The shell did not receive the complete Settings draft")
        assert active["typography"] == typography("harbor")
        assert active["icons"] == icons("harbor")
        assert active["visuals"] == {
            **self.defaults, "style": "classic", "density": "compact", "dock_icons": "large", "effects": "minimal",
        }
        assert desktop["motion"] == (revision == 1)
        assert active["studio"] == (revision == 3)
        assert (active["colors"] == self.colors) == (revision != 3)
        assert active["background"] == "harbor-west.png" and desktop["pixels"] == self.west
        assert self.cli("appearance", "get") == committed
        if revision == 1:
            assert self.cli("appearance", "history")["entries"] == []
            assert not (self.config / "foot/theme.ini").exists()
            assert not (self.config / "crowbaros/ghostty.conf").exists()

    def saved(self, shell, revision, theme, before=None):
        desktop = json.loads(shell.readline())
        if before is not None:
            assert time.monotonic() < before, "Desktop restored too late to distinguish cancellation from expiry"
        assert not desktop["trial"]
        active = desktop["active"]
        current = self.cli("appearance", "get")
        assert "trial" not in current
        assert current["revision"] == desktop["revision"] == revision, (
            f"Expected revision {revision}, command read {current['revision']}, shell read {desktop['revision']}"
        )
        assert current["theme_id"] == active["theme_id"] == theme
        if revision:
            assert active.get("cursor") == cursor(theme)
            family = "solid" if theme == "harbor" else "outline"
            source = "adjustment" if theme == "harbor" else "default"
            assert current["cursor"] == {
                "family": {"value": family, "choice": family, "source": source, "choice_source": source},
                "size": {"value": 40, "choice": 40, "source": "locked", "choice_source": "locked"},
                "adjustment": cursor(theme)["adjustment"],
            }
            assert active.get("icons") == icons(theme)
            assert current["icons"]["adjustment"] == icons(theme)["adjustment"]
            for field, choice in ICONS.items():
                masked = current["studio"] and field == "folder"
                assert current["icons"][field] == {
                    "choice": choice, "choice_source": "locked",
                    "value": "neutral" if masked else choice, "source": "studio" if masked else "locked",
                }
            assert active.get("typography") == typography(theme)
            assert current["typography"] == {
                "interface": {
                    **INTERFACE, "source": "locked", "adjustment": INTERFACE if theme == "harbor" else None,
                },
                "monospace": (
                    {**MONOSPACE, "source": "adjustment", "adjustment": MONOSPACE}
                    if theme == "harbor" else self.default_fonts["monospace"]
                ),
            }
            assert current["visuals"] == active["visuals"] == {
                **self.defaults, "style": "classic", "density": "compact", "dock_icons": "large", "effects": "minimal",
            }
        assert current["reduced_motion"] == desktop["motion"] == (revision <= 1)
        assert current["studio"] == active["studio"] == (revision == 3)
        assert current["high_contrast"] == (active["contrast"] == "high") == (revision == 7)
        assert not current["contrast_adjusted"] and active["contrast"] != "adjusted"
        assert current["background"] == active["background"]
        assert current["background_revision"] == active.get("background_revision")
        assert not active["background_path"]
        colors = active["colors"]
        if theme == "harbor":
            assert current["personal_theme"] and current["selected_background"] == "harbor-west.png"
            assert current["wallpaper_revision"] == current["background_revision"]
            assert desktop["pixels"] == self.west
            if current["high_contrast"]:
                assert colors["canvas"] == "#000000" and colors["text"] == "#ffffff"
                assert current["accent"]["choice"] == self.colors["accent"]
                assert current["accent"]["source"] == "accessibility"
            else:
                assert (colors == self.colors) == (not current["studio"])
        with self.peer("viewer") as viewer:
            view = json.loads(viewer.readline())
            assert view == {
                "theme_id": theme, "background": current["background"],
                "accent": colors["accent"], "canvas": colors["canvas"],
                "icons": current["icons"]["treatment"]["value"],
                "neutral_folders": current["studio"],
            }
        if revision:
            foot = (self.config / "foot/theme.ini").read_text()
            assert f"(theme: {theme})" in foot
            assert f"background={colors['canvas'][1:]}" in foot
            ghostty = (self.config / "crowbaros/ghostty.conf").read_text()
            assert f"background = {colors['canvas']}" in ghostty
        return current

    def previews(self, shell, committed):
        self.before_preview = inventory(self.home)
        history = self.cli("appearance", "history")
        for owner in ["command", "editor"]:
            started = time.monotonic()
            if owner == "command":
                receipt = self.cli("theme", "preview", "nullkeel-light")
                deadline = started + receipt["expires_in_seconds"] - 1
                self.assert_preview(shell, committed, receipt)
                canceled = self.cli("theme", "cancel", receipt["trial_id"])
                assert canceled["revision"] == committed["revision"]
                assert self.cli("appearance", "get") == committed
            else:
                with self.peer("editor") as editor:
                    receipt = json.loads(editor.readline())
                    deadline = started + receipt["expires_in_seconds"] - 1
                    self.assert_preview(shell, committed, None)
            assert self.saved(shell, committed["revision"], "harbor", before=deadline) == committed
            assert self.cli("appearance", "history") == history
            assert inventory(self.home) == self.before_preview
        print("Cancel and editor SIGKILL restored Harbor before expiry without changing account files or history.")

    def assert_preview(self, shell, committed, receipt, *, via_dark=False):
        preview = json.loads(shell.readline())
        if via_dark and preview["trial"] and preview["active"]["theme_id"] == "nullkeel-dark":
            assert preview["revision"] == committed["revision"]
            preview = json.loads(shell.readline())
        assert preview["trial"] and preview["active"]["theme_id"] == "nullkeel-light", preview
        assert preview["revision"] == committed["revision"]
        assert preview["active"]["visuals"] == committed["visuals"]
        assert (preview["active"]["contrast"] == "high") == committed["high_contrast"]
        if committed["high_contrast"]:
            colors = preview["active"]["colors"]
            assert colors["canvas"] == "#ffffff" and colors["text"] == "#000000"
        assert preview["active"]["typography"] == typography("nullkeel-light")
        assert preview["active"]["icons"] == icons("nullkeel-light")
        assert preview["active"]["cursor"] == cursor("nullkeel-light")
        current = self.cli("appearance", "get")
        if receipt is not None:
            trial = current.pop("trial")
            assert trial["trial_id"] == receipt["trial_id"]
            assert trial["theme_id"] == receipt["theme_id"] == "nullkeel-light"
            assert trial["base_revision"] == receipt["base_revision"] == committed["revision"]
        assert current == committed
        assert inventory(self.home) == self.before_preview

    def agent_undo(self):
        raw = self.run("crowbar", "describe")
        assert len(raw.encode()) <= MAX_CATALOG_BYTES
        actions = {(a["thing"], a["act"]): a for a in json.loads(raw)["actions"]}

        def invoke(key, arguments, mutates):
            action = actions[key]
            assert action["mutates"] == mutates and not action["needs_root"]
            assert arguments.keys() <= action["input_schema"]["properties"].keys()
            result = self.run("crowbar", *key, "--json", "--input", "-", data=json.dumps(arguments))
            assert len(result.encode()) <= MAX_ACTION_OUTPUT_BYTES
            return json.loads(result)

        current = invoke(("appearance", "get"), {}, False)
        assert current["theme_id"] == "nord" and current["revision"] == 5
        undo = invoke(("theme", "undo"), {"revision": 5, "expected_revision": 5}, True)
        assert undo["status"] == "applied" and undo["theme_id"] == "harbor"
        entries = self.cli("appearance", "history")["entries"]
        assert [e["revision"] for e in entries] == [6, 5, 4, 3, 2, 1]
        assert entries[0]["source"] == "undo" and entries[0]["from_agent"]
        assert entries[1]["source"] == "theme" and not entries[1]["from_agent"]
        assert entries[4]["fields"] == ["reduced-motion"]
        assert "appearance-fixture" not in json.dumps(entries)

    def exercise(self):
        self.create_theme()
        self.interrupt_first_save()
        with self.desktop() as shell:
            initial = self.saved(shell, 0, "nullkeel-dark")
            self.defaults = initial["visuals"]
            self.default_fonts = initial["typography"]
            current = initial
            with self.peer("settings") as settings:
                for revision in range(1, 5):
                    assert settings.readline() == f"preview {revision}\n".encode()
                    self.editing(shell, revision, current)
                    settings.write(b"+")
                    assert int(settings.readline()) == revision
                    current = self.saved(shell, revision, "harbor")
                    settings.write(b"+")
                print("Settings retried a blocked first save. Style, density, dock icons and effects survived motion and Studio Mode changes.")
                assert settings.readline() == b"draft\n"
                self.before_preview = inventory(self.home)
                self.assert_preview(shell, current, None, via_dark=True)
                settings.write(b"+")
                assert settings.readline() == b"away\n"
                assert self.saved(shell, 4, "harbor") == current
                print("The shell previewed settings and artwork before Save. Leaving Appearance restored Harbor.")
                self.previews(shell, current)
                self.run("crowbar", "theme", "apply", "missing-design", "--json", error="invalid-input")
                assert self.cli("appearance", "get") == current
                assert self.cli("theme", "apply", "nord")["revision"] == 5
                self.saved(shell, 5, "nord")
                settings.write(b"+")
            self.agent_undo()
            restored = self.saved(shell, 6, "harbor")
            assert restored == {**current, "revision": 6}
            print("The stale Settings draft could not overwrite Nord. The discovered Agent actions queried and undid that switch.")
        palette = self.config / "foot/theme.ini"
        expected = palette.read_bytes()
        palette.unlink()
        with self.desktop() as shell:
            assert self.saved(shell, 6, "harbor") == restored
            assert palette.read_bytes() == expected
            high = self.cli("appearance", "set", "--high-contrast", "true")
            report = high.pop("applications")
            assert report["revision"] == 7 and report["foot"] == "restart-required"
            assert self.saved(shell, 7, "harbor") == high
            self.previews(shell, high)
            print("High contrast followed both Light trials and returned to dark Harbor on cancellation.")
        reset = self.cli("appearance", "reset")
        assert reset["revision"] == 8 and reset["theme_id"] == "nullkeel-dark"
        assert reset["automation_paused"] and reset["high_contrast"] and not reset["reduced_motion"]
        assert reset["visuals"] == self.defaults
        assert reset["typography"] == self.default_fonts
        assert reset["icons"] == initial["icons"]
        assert reset["cursor"] == initial["cursor"]
        print("The 40 px lock followed trials and theme switches. Solid stayed with Harbor. Reset restored Outline at 24 px.")
        print("The icon lock followed trials, switches and Undo. Studio Mode kept Gold under neutral folders. Reset cleared the lock.")
        print("The interface lock followed previews and switches. Harbor kept its own monospace. Reset cleared both.")
        print("Restart restored the missing Foot palette. Offline recovery retained high contrast and the motion preference.")
        assert self.connected == PEERS.keys(), f"Missing peers: {sorted(PEERS.keys() - self.connected)}"
        print(f"Revision {reset['revision']} reached with peers {', '.join(sorted(self.connected))}.")


def main():
    if not __debug__:
        raise SystemExit("Run without Python optimization so assertions are checked.")
    parser = argparse.ArgumentParser(description="Check the saved appearance from creation through recovery.")
    parser.add_argument("--interface-packages", nargs="+", default=[], help="Share Cargo features with Interface tests")
    programs = binaries(parser.parse_args().interface_packages)
    with tempfile.TemporaryDirectory(prefix="appearance-") as folder, socket.socket(socket.AF_UNIX) as listener:
        Account(Path(folder), programs, listener).exercise()


if __name__ == "__main__":
    main()
