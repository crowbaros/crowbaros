import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

SUITE = r'''
#[test]
fn uses_this_stub() {
    let profile = std::path::Path::new(env!("CARGO_BIN_EXE_crowbar-lever")).parent().unwrap();
    let output = std::process::Command::new(profile.join("examples/stub")).output().unwrap();
    assert_eq!(output.stdout, std::env::var("WANTED").unwrap().as_bytes());
    assert_eq!(std::env::var("CROWBAR_CAPACITY_HELD").unwrap(), include_str!("../reservation"));
}

#[test]
fn another_test() { panic!("the filter was lost") }
'''


@unittest.skipUnless(shutil.which("cargo"), "needs Cargo to build a local test package")
class LeverSuite(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir="/tmp")))
        self.env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_BUILD_JOBS="1",
                        CARGO_TARGET_DIR=str(self.root / "shared target"),
                        CARGO_BUILD_BUILD_DIR=str(self.root / "shared build"),
                        CROWBAR_CAPACITY_DIR=str(self.root / "room"),
                        CROWBAR_OUTPUTS_DIR=str(self.root / "outputs"), CROWBAR_SCRATCH=str(self.root))
        for key in ("CROWBAR_CAPACITY", "CROWBAR_CAPACITY_HELD", "GITHUB_ACTIONS"):
            self.env.pop(key, None)

    def checkout(self, name):
        root = self.root / name
        for directory in ("lever", "base", "third_party/gpui/packaging", "src", "examples", "tests"):
            (root / directory).mkdir(parents=True)
        for file in ("lever/suite.py", "base/capacity.py", "base/config.json", "base/outputs.py",
                     "base/owned.py", "base/scratch.py"):
            shutil.copyfile(ROOT / file, root / file)
        with (root / "base/capacity.py").open("a") as module:
            module.write("\nfrom functools import partial\n"
                         "reserve = partial(reserve, limits=lambda: Limits(1, 32 * GIB, 0.0))\n")
        (root / "third_party/gpui/packaging/prepare-gpui.py").write_text(
            'import os, pathlib\npathlib.Path("reservation").write_text(os.environ["CROWBAR_CAPACITY_HELD"])\n')
        (root / "Cargo.toml").write_text('[package]\nname = "crowbar-lever"\nversion = "0.1.0"\nedition = "2021"\n')
        (root / "src/main.rs").write_text('fn main() {}')
        (root / "tests/suite.rs").write_text(SUITE)
        subprocess.run(["cargo", "generate-lockfile"], cwd=root, env=self.env, check=True)
        return root

    def check_suite(self, root, wanted, success=True):
        result = subprocess.run([sys.executable, root / "lever/suite.py", "--exact", "uses_this_stub"],
                                cwd=self.root, env=dict(self.env, WANTED=wanted), timeout=60,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.assertEqual(result.returncode == 0, success, result.stdout)
        self.assertEqual("test uses_this_stub ... ok" in result.stdout, success, result.stdout)

    def test_fresh_and_changed_stubs_are_built_in_the_checkout_that_uses_them(self):
        self.env["CROWBAR_CAPACITY_DIR"] = "room"
        first = self.checkout("first checkout")
        second = self.checkout("second checkout")
        for root, value in ((first, "first"), (second, "second"), (first, "edited")):
            (root / "examples/stub.rs").write_text(f'fn main() {{ print!("{value}"); }}')
            self.check_suite(root, value)
        self.check_suite(second, "second")
        self.assertTrue((self.root / "room" / "gate").is_file())
        self.assertFalse((first / "room").exists())
        self.assertFalse((second / "room").exists())
        self.assertFalse((self.root / "shared target").exists())
        self.assertFalse((self.root / "shared build").exists())

    def test_a_failed_build_never_runs_the_old_example(self):
        root = self.checkout("checkout")
        stub = root / "examples/stub.rs"
        stub.write_text('fn main() { print!("built"); }')
        self.check_suite(root, "built")
        stub.write_text('compile_error!("cannot build this stub");')
        self.check_suite(root, "built", success=False)

    def test_stopping_the_runner_stops_preparation_and_clears_scratch(self):
        root = self.checkout("checkout")
        (root / "third_party/gpui/packaging/prepare-gpui.py").write_text(
            'import os, signal, sys, time\n'
            'def stop(number, frame):\n    os.write(1, b"stopped\\n")\n    sys.exit(128 + number)\n'
            'signal.signal(signal.SIGTERM, stop)\n'
            'os.write(1, os.fsencode(os.environ["TMPDIR"]) + b"\\n")\ntime.sleep(5)\n')
        with subprocess.Popen([sys.executable, root / "lever/suite.py", "uses_this_stub"], cwd=self.root,
                              env=self.env, stdout=subprocess.PIPE, text=True) as child:
            folder = Path(child.stdout.readline().strip())
            self.assertTrue(folder.is_dir())
            child.terminate()
            output, _ = child.communicate(timeout=15)
            self.assertEqual(output, "stopped\n")
            self.assertEqual(child.returncode, 128 + signal.SIGTERM)
            self.assertFalse(folder.exists())
