"""prepare-gpui.py: GPUI's source is made again only when what it is made from,
or the source itself, has changed. Each test prepares small crates with independent
versions side by side."""
import hashlib
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import tomllib
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("prepare_gpui", Path(__file__).with_name("prepare-gpui.py"))
prepare_gpui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare_gpui)

PATCH = """--- a/gpui/src/lib.rs
+++ b/gpui/src/lib.rs
@@ -1 +1 @@
-pub fn frames() -> u32 { 60 }
+pub fn frames() -> u32 { 0 }
"""


def crate(name, version, files):
    """A .crate archive: a gzipped tar of `name`-`version`/ holding `files`."""
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w:gz") as tar:
        for path, text in files.items():
            info = tarfile.TarInfo(f"{name}-{version}/{path}")
            info.size = len(text)
            tar.addfile(info, io.BytesIO(text.encode()))
    return archive.getvalue()


class Patches(unittest.TestCase):
    def test_cargo_locks_the_prepared_crates_at_their_pinned_versions(self):
        workspace = prepare_gpui.ROOT.parents[1]
        overrides = tomllib.loads((workspace / "Cargo.toml").read_text())["patch"]["crates-io"]
        packages = tomllib.loads((workspace / "Cargo.lock").read_text())["package"]
        for name, version, directory, _ in prepare_gpui.CRATES:
            with self.subTest(crate=name):
                self.assertEqual(workspace / overrides[name]["path"], prepare_gpui.ROOT / "gpui-source" / directory)
                sources = [p.get("source") for p in packages if p["name"] == name and p["version"] == version]
                self.assertEqual(sources, [None])

    def test_every_patch_file_is_applied_and_every_applied_patch_is_a_file(self):
        files = sorted(path.name for path in (prepare_gpui.ROOT / "patches").glob("*.patch"))
        self.assertEqual(sorted(prepare_gpui.PATCHES), files)
        self.assertEqual(len(set(prepare_gpui.PATCHES)), len(prepare_gpui.PATCHES))


class Prepare(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / ".upstream-cache").mkdir()
        self.crates = []
        for name, version, directory, files in [
            ("gpui-pre", "0.1.0", "gpui", {"src/lib.rs": "pub fn frames() -> u32 { 60 }\n",
                                           "Cargo.toml": "[package]\nname = \"gpui-pre\"\n"}),
            ("gpui-pre-linux", "0.2.0", "gpui_linux", {"src/lib.rs": "pub fn wayland() {}\n"}),
        ]:
            archive = crate(name, version, files)
            (self.root / f".upstream-cache/{name}-{version}.crate").write_bytes(archive)
            self.crates.append((name, version, directory, hashlib.sha256(archive).hexdigest()))
        (self.root / "patches").mkdir()
        (self.root / "patches/still.patch").write_text(PATCH)
        self.source = self.root / "gpui-source/gpui/src/lib.rs"

    def prepare(self):
        return prepare_gpui.prepare(self.root, crates=self.crates, patches=["still.patch"])

    def test_makes_the_patched_source(self):
        self.assertTrue(self.prepare())
        self.assertEqual(self.source.read_text(), "pub fn frames() -> u32 { 0 }\n")
        self.assertEqual((self.root / "gpui-source/gpui_linux/src/lib.rs").read_text(),
                         "pub fn wayland() {}\n")

    def test_leaves_a_source_made_from_the_same_patches(self):
        self.prepare()
        made = self.source.stat().st_mtime_ns
        self.assertFalse(self.prepare())
        self.assertEqual(self.source.stat().st_mtime_ns, made)

    def test_makes_it_again_when_a_patch_changes(self):
        self.prepare()
        (self.root / "patches/still.patch").write_text(PATCH.replace("{ 0 }", "{ 1 }"))
        self.assertTrue(self.prepare())
        self.assertEqual(self.source.read_text(), "pub fn frames() -> u32 { 1 }\n")

    def test_refresh_drops_a_crate_removed_from_the_recipe(self):
        self.prepare()
        self.crates.pop()
        self.assertTrue(self.prepare())
        self.assertFalse((self.root / "gpui-source/gpui_linux").exists())
        self.assertEqual(self.source.read_text(), "pub fn frames() -> u32 { 0 }\n")

    def test_makes_it_again_when_the_source_was_edited(self):
        self.prepare()
        self.source.write_text("pub fn frames() -> u32 { 7 }\n")
        self.assertTrue(self.prepare())
        self.assertEqual(self.source.read_text(), "pub fn frames() -> u32 { 0 }\n")

    def test_makes_it_again_when_a_file_was_added(self):
        self.prepare()
        (self.root / "gpui-source/gpui_linux/src/extra.rs").write_text("\n")
        self.assertTrue(self.prepare())
        self.assertFalse((self.root / "gpui-source/gpui_linux/src/extra.rs").exists())

    def test_makes_it_again_over_a_source_from_before_the_recipe(self):
        self.prepare()
        (self.root / "gpui-source" / prepare_gpui.MARKER).write_text(self.crates[0][3] + "\n")
        self.assertTrue(self.prepare())

    def test_refuses_an_archive_that_is_not_the_pinned_one(self):
        (self.root / ".upstream-cache/gpui-pre-linux-0.2.0.crate").write_bytes(b"not it")
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertFalse((self.root / "gpui-source").exists())
        # It is removed, so the next run downloads it again.
        self.assertFalse((self.root / ".upstream-cache/gpui-pre-linux-0.2.0.crate").exists())

    def test_keeps_no_download_that_does_not_match(self):
        (self.root / ".upstream-cache/gpui-pre-linux-0.2.0.crate").unlink()

        class Response(io.BytesIO):
            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

        with mock.patch.object(prepare_gpui.urllib.request, "urlopen",
                               lambda *_, **__: Response(b"a truncated download")):
            with self.assertRaises(SystemExit):
                self.prepare()
        self.assertEqual(sorted(p.name for p in (self.root / ".upstream-cache").iterdir()),
                         ["gpui-pre-0.1.0.crate"])
        self.assertFalse((self.root / "gpui-source").exists())

    def test_refuses_a_directory_it_did_not_make(self):
        (self.root / "gpui-source").mkdir()
        with self.assertRaises(SystemExit):
            self.prepare()


if __name__ == "__main__":
    unittest.main()
