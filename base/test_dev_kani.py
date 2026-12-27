# SPDX-License-Identifier: MIT
"""Developer setup with a private home, tiny archives and stand-ins for the upstream installers."""
from contextlib import redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
from unittest.mock import patch

import crowbar_dev
import dev_kani
import image
import rootfs
from test_void_base import PinFixture


def executable(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
    path.chmod(0o755)


class KaniSetup(PinFixture):
    def setUp(self):
        super().setUp()
        self.home = self.cache.parent / "developer home"
        self.bin = self.home / ".local/bin"
        self.stable = self.cache.parent / "pinned Rust"
        self.stable_bin = self.stable / "bin"
        self.cargo_home = self.home / ".cargo"
        self.started = []
        self.interrupt = False
        self.enterContext(patch.dict(os.environ, HOME=str(self.home), PATH=f"{self.bin}:{os.defpath}", clear=True))
        self.enterContext(patch.object(image, "rust_toolchain", return_value=self.stable))
        self.enterContext(patch.object(crowbar_dev, "elevate_command", side_effect=AssertionError("unexpected root act")))
        self.enterContext(redirect_stdout(io.StringIO()))
        for tool in ("gcc", "patch"):
            executable(self.bin / tool, "exit 1")
        executable(self.stable_bin / "cargo", """
if [ "$1" = --version ]; then echo pinned-cargo; exit; fi
bin=${CARGO_HOME:-$HOME/.cargo}/bin
case ":$PATH:" in
    *":$bin:"*) ;;
    *) PATH=$bin:$PATH ;;
esac
exec "cargo-$1" "$@"
""")
        for tool in ("rustfmt", "cargo-fmt"):
            executable(self.stable_bin / tool, "echo pinned-fmt")
        executable(self.stable_bin / "cargo-clippy", "echo pinned-clippy")
        executable(self.stable_bin / "clippy-driver", "exit 0")

        self.pin(dev_kani, "NIGHTLY_SHA256", dev_kani.NIGHTLY_URL,
                 self.tar("rust-nightly-x86_64-unknown-linux-gnu/install.sh", b"installer"))
        self.pin(dev_kani, "KANI_LINUX_X86_64_SHA256", dev_kani.KANI_LINUX_X86_64_URL, b"bundle")
        self.pin(dev_kani, "PROXY_SHA256", dev_kani.PROXY_URL,
                 self.tar(f"{dev_kani.PROXY_NAME}/Cargo.lock", b"locked"))
        self.curl = rootfs.run
        self.enterContext(patch.object(rootfs, "run", self.run_command))

    def pin(self, module, name, url, data):
        self.downloads[url] = data
        self.enterContext(patch.object(module, name, hashlib.sha256(data).hexdigest()))

    def run_command(self, *args, **kwargs):
        cmd = list(map(str, args))
        if cmd[0] == "curl":
            return self.curl(*args)
        if cmd[1].endswith("/prepare-gpui.py"):
            return
        if cmd[0] == "bash":
            self.assertEqual(Path(cmd[1]).read_bytes(), b"installer")
            prefix = Path(cmd[2].removeprefix("--prefix="))
            (prefix / "lib/rustlib/x86_64-unknown-linux-gnu/lib").mkdir(parents=True)
            for tool in ("rustc", "cargo"):
                executable(prefix / "bin" / tool, "echo nightly")
            return

        env = kwargs["env"]
        stage = Path(env["KANI_HOME"])
        self.assertTrue(stage.resolve().is_relative_to(self.cache))
        self.assertTrue(Path(env["CARGO_HOME"]).resolve().is_relative_to(self.cache))
        self.started.append(cmd)
        if "install" in cmd:
            self.assertIn(str(self.stable_bin / "cargo"), cmd)
            self.assertIn("--locked", cmd)
            self.assertEqual(Path(cmd[cmd.index("--root") + 1]), stage)
            self.assertEqual((Path(cmd[cmd.index("--path") + 1]) / "Cargo.lock").read_bytes(), b"locked")
            for tool in ("cargo-kani", "kani"):
                executable(stage / "bin" / tool, f"""
test "$("$CARGO" --version)" = nightly
test "$(cargo --version)" = nightly
test -d "$KANI_HOME/kani-{dev_kani.KANI_VERSION}"
echo 'Kani Rust Verifier {dev_kani.KANI_VERSION} (cargo plugin)'
""")
            return
        self.assertEqual(cmd[:3], [str(stage / "bin/cargo-kani"), "setup", "--use-local-bundle"])
        self.assertEqual(env.get("TAR_OPTIONS"), "--no-same-owner")
        self.assertEqual(Path(cmd[3]).read_bytes(), b"bundle")
        self.assertEqual(cmd[4], "--use-local-toolchain")
        release = stage / f"kani-{dev_kani.KANI_VERSION}"
        for tool in ("kani-driver", "kani-compiler", "cbmc"):
            executable(release / "bin" / tool, "exit 0")
        if self.interrupt:
            raise InterruptedError
        (release / "toolchain").symlink_to(cmd[5])
        (release / "rust-toolchain-version").write_text(f"{dev_kani.KANI_TOOLCHAIN}-x86_64-unknown-linux-gnu")

    def snapshot(self):
        return {p: (p.lstat().st_ino, p.lstat().st_mtime_ns) for p in self.cache.parent.rglob("*")}

    def check_ordinary_tools(self):
        for suffix in ("", f":{self.cargo_home}/bin"):
            env = dict(os.environ, PATH=os.environ["PATH"] + suffix)
            for command, version in (([], "cargo"), (["fmt"], "fmt"), (["clippy"], "clippy")):
                result = subprocess.check_output(["cargo", *command, "--version"], env=env, text=True)
                self.assertEqual(result.strip(), f"pinned-{version}")

    def test_only_setup_kani_installs_the_verifier(self):
        crowbar_dev.main(["setup", "kani", "--dry-run"])
        self.assertFalse((self.bin / "cargo").exists())
        with patch.object(crowbar_dev, "setup_packages") as packages:
            crowbar_dev.main(["setup"])
        self.assertTrue(packages.call_args.kwargs["install_vm"])
        self.assertEqual(len(self.downloads), 3)
        self.assertFalse((self.bin / "cargo-kani").exists())

    def test_a_first_install_requests_the_missing_build_tools_once_and_skips_vm_setup(self):
        def install(argv, *, cwd, snapshot_label):
            self.assertEqual(argv[-2], "_setup-root")
            plan = json.loads(Path(argv[-1]).read_text())
            self.assertEqual(plan["packages"], crowbar_dev.CFG["build_packages"])
            self.assertFalse(plan["install_vm"])
            self.assertTrue(snapshot_label)
            executable(self.bin / "gcc", "exit 1")

        os.environ["PATH"] = str(self.bin)
        (self.bin / "gcc").unlink()
        with patch.object(crowbar_dev, "elevate_command", side_effect=install) as elevate:
            crowbar_dev.main(["setup", "kani"])
            crowbar_dev.main(["setup", "kani"])
        elevate.assert_called_once()

    def test_setup_without_rustup_and_a_repeat_changes_nothing(self):
        cache_link = self.home / "cache"
        cache_link.symlink_to(self.cache)
        self.enterContext(patch.object(rootfs, "CACHE", cache_link))
        crowbar_dev.main(["setup", "kani"])
        self.check_ordinary_tools()
        self.assertFalse(self.cargo_home.exists())
        self.assertFalse((self.home / ".rustup").exists())
        snapshot = self.snapshot()
        crowbar_dev.main(["setup", "kani"])
        self.assertEqual(self.snapshot(), snapshot)
        self.assertEqual(len(self.started), 2)

    def test_the_launcher_finds_the_installation_from_another_home(self):
        crowbar_dev.main(["setup", "kani"])
        other = self.home.parent / "harness home"
        other.mkdir()
        with patch.dict(os.environ, HOME=str(other)):
            self.check_ordinary_tools()
            self.assertIsNone(dev_kani.check_kani_available())
            del os.environ["HOME"]
            os.environ["CARGO_HOME"] = str(other / ".cargo")
            self.check_ordinary_tools()
            self.assertIsNone(dev_kani.check_kani_available())

    def test_setup_preserves_unrelated_commands(self):
        for tool in ("cargo", "cargo-kani", "kani"):
            with self.subTest(tool=tool):
                destination = self.bin / tool
                destination.symlink_to("unrelated")
                with self.assertRaisesRegex(SystemExit, "Keeping the existing"):
                    crowbar_dev.main(["setup", "kani"])
                self.assertEqual(destination.readlink(), Path("unrelated"))
                destination.unlink()
        self.assertEqual(len(self.downloads), 3)

    def test_existing_rustup_proxies_never_displace_the_pinned_subcommands(self):
        self.cargo_home = self.home / "custom cargo"
        os.environ["CARGO_HOME"] = str(self.cargo_home)
        settings = self.home / ".rustup/settings.toml"
        settings.parent.mkdir()
        settings.write_text('default_toolchain = "other"')
        proxy = self.cargo_home / "bin/rustup"
        executable(proxy, "exit 87")
        for tool in ("cargo", "cargo-fmt", "cargo-clippy", "cargo-kani"):
            (proxy.parent / tool).symlink_to(proxy)
        before = self.snapshot()
        crowbar_dev.main(["setup", "kani"])
        self.check_ordinary_tools()
        after = self.snapshot()
        for path in (settings, *proxy.parent.iterdir()):
            self.assertEqual(before[path], after[path])

    def test_a_successful_command_with_the_wrong_version_fails_the_check(self):
        other = self.home / "other"
        executable(other / "cargo", "echo other-cargo")
        os.environ["PATH"] = f"{other}:{os.environ['PATH']}"
        with self.assertRaisesRegex(SystemExit, "Expected pinned-cargo, found other-cargo"):
            crowbar_dev.main(["setup", "kani"])

    def test_each_bad_download_stops_before_setup_and_leaves_cargo_working(self):
        for url, content in list(self.downloads.items()):
            with self.subTest(url=url):
                self.downloads[url] = b"wrong"
                with self.assertRaisesRegex(SystemExit, "pinned SHA-256"):
                    crowbar_dev.main(["setup", "kani"])
                self.assertFalse((self.bin / "cargo-kani").is_symlink())
                self.check_ordinary_tools()
                self.downloads[url] = content
        self.assertEqual(self.started, [])

    def test_interrupted_setup_leaves_no_plugin_and_a_retry_finishes(self):
        self.interrupt = True
        with self.assertRaisesRegex(SystemExit, "Kani setup stopped"):
            crowbar_dev.main(["setup", "kani"])
        self.assertFalse((self.bin / "cargo-kani").is_symlink())
        self.assertFalse((self.home / ".local/share/crowbaros/kani").is_symlink())
        self.check_ordinary_tools()
        self.interrupt = False
        crowbar_dev.main(["setup", "kani"])
        self.assertIsNone(dev_kani.check_kani_available())
