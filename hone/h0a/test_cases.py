import errno
import itertools
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import cases, isolation, probe, verify


BRANCH = b"""    if crowbar_protocol::lever::is_instance_sign_in_hint(stripped) {
        return stripped.to_string();
    }
"""


def samples():
    files = dict.fromkeys(cases.EXCERPTS, b"source\n")
    files[cases.FORMATTER] = b"before\n" + BRANCH + b"after\n"
    files["AGENTS.md"] = cases.CONTRACT.encode()
    return files


class ReconstructionTests(unittest.TestCase):
    def test_only_the_unique_branch_changes(self):
        surroundings = (b"", b"other code\n", BRANCH[:50], BRANCH[-31:], bytes(range(256)))
        for left, right in itertools.product(surroundings, repeat=2):
            source = left + BRANCH + right
            self.assertEqual(cases.reconstruct(source, retain=False), left + right)
            self.assertEqual(cases.reconstruct(source, retain=True), left + BRANCH.replace(
                b"if ", b"let sign_in = "
            ).replace(b" {", b";\n    if sign_in {") + right)
        for source in (b"", BRANCH[:-1], BRANCH * 2):
            with self.assertRaises(ValueError):
                cases.reconstruct(source, retain=True)

    def test_excerpts_are_inclusive_and_exclude_other_lines(self):
        with (
            patch.object(cases, "EXCERPTS", {"path": [(2, 3), (5, 5)]}),
            patch.object(cases, "git", side_effect=[
                cases.PARENT.encode(), b"omit\na\nb\nomit\nc\nomit\n",
            ]) as git,
        ):
            self.assertEqual(cases.inputs()["path"], b"a\nb\n\nc\n")
            git.assert_called_with(cases.ROOT, "cat-file", "blob", f"{cases.FIXED}:path")

    def test_unexpected_parent_or_extra_file_stops_preparation(self):
        with patch.object(cases, "git", return_value=b"other"), self.assertRaises(ValueError):
            cases.inputs()
        with tempfile.TemporaryDirectory() as root, self.assertRaises(ValueError):
            cases.prepare(Path(root) / "repo", samples() | {"notes": b"extra"}, b"change")


class RepositoryTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)
        self.repo = self.root / "project"
        self.review = cases.prepare(self.repo, samples(), b"change")

    def test_same_content_recreates_revisions_and_the_brief_only_varies_by_revision(self):
        cases.check_project(self.repo, self.review)
        self.assertEqual(self.review, cases.prepare(self.root / "copy", samples(), b"change"))
        other = cases.prepare(self.root / "other", samples(), b"another change")
        self.assertEqual(self.review["base"], other["base"])
        self.assertNotEqual(self.review["head"], other["head"])
        self.assertEqual(self.review["brief"].replace(self.review["head"], other["head"]), other["brief"])

    def test_unreachable_object_is_an_exposure(self):
        extra = self.root / "extra"
        extra.write_text("unrelated")
        cases.git(self.repo, "hash-object", "-w", extra)
        with self.assertRaises(ValueError):
            cases.check_project(self.repo, self.review)

    def test_a_remote_is_an_exposure(self):
        cases.git(self.repo, "remote", "add", "origin", "../extra")
        with self.assertRaises(ValueError):
            cases.check_project(self.repo, self.review)

    def test_untracked_file_even_inside_git_is_an_exposure(self):
        for name in ("notes", ".git/notes"):
            extra = self.repo / name
            extra.write_text("extra")
            with self.assertRaises(ValueError):
                cases.check_project(self.repo, self.review)
            extra.unlink()

    def test_archive_must_include_every_tracked_path(self):
        executable = self.repo / "program"
        executable.write_bytes(bytes(range(256)))
        executable.chmod(0o755)
        (self.repo / "alias").symlink_to("program")
        cases.git(self.repo, "add", "alias", "program")
        cases.git(self.repo, "commit", "-qm", "Include a program and a link")
        with patch.object(cases, "ROOT", self.repo), patch.object(cases, "FIXED", "HEAD"):
            archive = self.root / "full"
            verify.extract(archive)
            self.assertEqual((archive / cases.FORMATTER).read_bytes(), b"change")
            self.assertEqual((archive / "alias").readlink(), Path("program"))
            self.assertTrue((archive / "program").stat().st_mode & 0o100)
            self.assertEqual((archive / "program").read_bytes(), executable.read_bytes())
            (self.repo / ".gitattributes").write_text("AGENTS.md export-ignore\n")
            cases.git(self.repo, "add", ".gitattributes")
            cases.git(self.repo, "commit", "-qm", "Exclude a path from archives")
            with self.assertRaises(ValueError):
                verify.extract(self.root / "partial")

    def test_export_substitution_cannot_change_a_proof_input(self):
        (self.repo / "version").write_text("$Format:%H$\n")
        (self.repo / ".gitattributes").write_text("version export-subst\n")
        cases.git(self.repo, "add", "version", ".gitattributes")
        cases.git(self.repo, "commit", "-qm", "Expand the revision when archiving")
        with (
            patch.object(cases, "ROOT", self.repo),
            patch.object(cases, "FIXED", "HEAD"),
            self.assertRaises(ValueError),
        ):
            verify.extract(self.root / "substituted")

    def test_missing_isolation_never_falls_back_to_host_execution(self):
        with patch.object(subprocess, "run", side_effect=FileNotFoundError) as start:
            with self.assertRaises(FileNotFoundError):
                isolation.isolated(self.repo, ["git", "status"])
            start.assert_called_once()
            self.assertEqual(start.call_args.args[0][0], "bwrap")

    def test_unsuccessful_child_cannot_pass_the_isolation_check(self):
        marker = self.root / "marker"
        marker.touch()
        for code in (0, 1):
            with patch.object(verify, "isolated", return_value=subprocess.CompletedProcess([], code, "")):
                with self.assertRaises((subprocess.CalledProcessError, ValueError)):
                    verify.probe(self.repo, self.review, marker)

    def test_readable_marker_or_writable_file_fails_the_probe(self):
        for mode in ("rb", "r+b"):
            with self.assertRaises(RuntimeError):
                probe.denied(self.repo / "AGENTS.md", mode, errno.ENOENT)


class BuildTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)
        self.project = self.root / "source"
        (self.project / "third_party/gpui").mkdir(parents=True)
        self.build = self.root / "build"
        self.build.mkdir()
        self.index = self.root / ".cargo/registry/index/index.crates.io-test"
        self.crates = self.root / ".cargo/registry/cache/index.crates.io-test"
        self.cache = self.root / ".cache/crowbaros/gpui"
        for path in (self.index, self.crates, self.cache):
            path.mkdir(parents=True)
        (self.index / "config.json").write_text("{}")
        (self.project / "Cargo.lock").write_text("package = []")
        env = patch.dict(os.environ, HOME=str(self.root), CARGO_HOME="", XDG_CACHE_HOME="")
        env.start()
        self.addCleanup(env.stop)

    def stage(self):
        def prepare(project, command, *, build):
            self.assertEqual((project, command), (self.project, isolation.PREPARE))
            (build / "gpui/gpui-source").mkdir()
            return subprocess.CompletedProcess(command, 0, "", "")

        with patch.object(isolation, "isolated", side_effect=prepare):
            isolation.prepare_build(self.project, self.build)
        self.assertTrue((self.project / "third_party/gpui/gpui-source").is_dir())

    def test_gpui_prefers_each_prepared_archive_and_accepts_a_cargo_copy(self):
        names = ("gpui-pre", "gpui-pre-linux", "gpui-pre-wgpu")
        for name in names:
            (self.crates / f"{name}-0.3.15.crate").write_text("registry")
        (self.cache / "gpui-pre-0.3.15.crate").write_text("prepared")
        (self.cache / "gpui-pre-linux-0.3.15.crate").write_text("linux")
        (self.crates / "gpui-pre-linux-0.3.15.crate").unlink()
        self.stage()
        cache = self.build / "cache/crowbaros/gpui"
        self.assertEqual(
            [(cache / f"{name}-0.3.15.crate").read_text() for name in names],
            ["prepared", "linux", "registry"],
        )

    def test_only_available_locked_entries_are_staged_for_offline_cargo(self):
        for name in ("gpui-pre", "gpui-pre-linux", "gpui-pre-wgpu"):
            (self.crates / f"{name}-0.3.15.crate").touch()
        (self.project / "Cargo.lock").write_text(
            '[[package]]\nname="small"\nversion="1"\nsource="registry"\n'
            '[[package]]\nname="unused"\nversion="2"\nsource="registry"\n'
        )
        entry = self.index / ".cache/sm/al/small"
        entry.parent.mkdir(parents=True)
        entry.write_text("index")
        (self.crates / "small-1.crate").write_text("source")
        (self.crates / "other-2.crate").touch()
        with patch.dict(os.environ, CARGO_HOME=str(self.root / ".cargo"), XDG_CACHE_HOME=str(self.build)):
            self.stage()
        files = {path.name for path in (self.build / "cargo").rglob("*") if path.is_file()}
        self.assertEqual(files, {"config.json", "small", "small-1.crate"})

    def test_missing_archive_or_ambiguous_registry_leaves_a_private_reason(self):
        compiler = subprocess.CompletedProcess(["rustc", "-Vv"], 0, "rustc version\n", "")
        for error, reason in ((FileNotFoundError, "gpui-pre-0.3.15.crate"), (ValueError, "registry/index")):
            if error is ValueError:
                (self.index.parent / "index.crates.io-other").mkdir()
            evidence = self.root / f"{error.__name__}.json"
            with patch.object(verify, "isolated", return_value=compiler) as run, self.assertRaises(error):
                verify.run_test(self.project, self.build, evidence, {"source": "fixture"})
            run.assert_called_once_with(self.project, compiler.args, build=self.build)
            data = json.loads(evidence.read_text())
            self.assertEqual(data["source"], "fixture")
            self.assertEqual(data["rustc"], compiler.stdout)
            self.assertIn(reason, data["error"])
            self.assertNotIn("prepare", data)
            self.assertNotIn("command", data)
            self.assertNotIn("returncode", data)

    def test_build_timeout_keeps_the_stage_without_recording_a_result(self):
        compiler = subprocess.CompletedProcess(["rustc", "-Vv"], 0, "rustc version\n", "")
        prepared = subprocess.CompletedProcess(isolation.PREPARE, 0, "ready", "")
        timeout = subprocess.TimeoutExpired(["private-argument"], 1800, output=b"partial", stderr=b"warning\xff")
        evidence = self.root / "record.json"
        with (
            patch.object(verify, "isolated", side_effect=[compiler, timeout]),
            patch.object(verify, "prepare_build", return_value=prepared),
            self.assertRaises(subprocess.TimeoutExpired),
        ):
            verify.run_test(self.project, self.build, evidence, {})
        data = json.loads(evidence.read_text())
        self.assertEqual(data["preparation"], verify.observation(prepared))
        self.assertEqual(data["command"], verify.COMMAND)
        self.assertIn("1800", data["error"])
        self.assertEqual(data["stdout"], "partial")
        self.assertEqual(data["stderr"], "warning\ufffd")
        self.assertNotIn("private-argument", evidence.read_text())
        self.assertNotIn("returncode", data)

    def test_compiler_errors_stay_with_the_build_and_do_not_start_preparation(self):
        evidence = self.root / "compiler.json"
        failure = subprocess.CompletedProcess(["rustc", "-Vv"], 1, "", "missing library")
        with (
            patch.object(verify, "isolated", return_value=failure),
            patch.object(verify, "prepare_build") as prepare,
            self.assertRaises(subprocess.CalledProcessError),
        ):
            verify.run_test(self.project, self.build, evidence, {})
        prepare.assert_not_called()
        data = json.loads(evidence.read_text())
        self.assertEqual(data["stderr"], "missing library")
        self.assertNotIn("prepare", data)
        self.assertNotIn("returncode", data)

    def test_failed_preparation_leaves_the_compiler_and_diagnostics_without_running_the_test(self):
        evidence = self.root / "record.json"
        for name in ("gpui-pre", "gpui-pre-linux", "gpui-pre-wgpu"):
            (self.cache / f"{name}-0.3.15.crate").touch()
        compiler = subprocess.CompletedProcess(["rustc", "-Vv"], 0, "rustc version\n", "")
        failure = subprocess.CompletedProcess(isolation.PREPARE, 1, "patching", "missing input")
        with (
            patch.object(verify, "isolated", return_value=compiler) as run,
            patch.object(isolation, "isolated", return_value=failure) as prepare,
            self.assertRaises(subprocess.CalledProcessError),
        ):
            verify.run_test(self.project, self.build, evidence, {})
        run.assert_called_once_with(self.project, compiler.args, build=self.build)
        prepare.assert_called_once_with(self.project, failure.args, build=self.build)
        data = json.loads(evidence.read_text())
        self.assertEqual(data["rustc"], compiler.stdout)
        self.assertEqual(data["prepare"], failure.args)
        self.assertEqual(data["preparation"], {"returncode": 1, "stdout": "patching", "stderr": "missing input"})
        self.assertNotIn("command", data)


class ObservationTests(unittest.TestCase):
    def test_early_failure_leaves_a_private_diagnostic_without_printing_it(self):
        for failure, reason in (
            (ValueError("archive mismatch"), "archive mismatch"),
            (subprocess.CalledProcessError(1, ["private-argument"], stderr=b"probe failure"), "probe failure"),
        ):
            with (
                tempfile.TemporaryDirectory() as root,
                patch.object(verify, "LAB", Path(root) / "private"),
                patch.object(verify, "run", side_effect=failure),
                patch("sys.argv", ["verify", "--inputs-only"]),
                patch.object(os, "umask"),
            ):
                with self.assertRaises(SystemExit) as exit:
                    verify.main()
                self.assertNotIn(reason, str(exit.exception))
                self.assertNotIn("private-argument", str(exit.exception))
                self.assertIn("H0a incomplete", str(exit.exception))
                output, = verify.LAB.iterdir()
                data = (output / "failure.json").read_text()
                self.assertIn(reason, data)
                self.assertNotIn("private-argument", data)
                self.assertFalse((output / "verified.json").exists())

    def test_no_evidence_is_created_under_a_writable_shared_parent(self):
        with tempfile.TemporaryDirectory() as root, patch.object(verify, "LAB", Path(root) / ".lab/hone"):
            verify.LAB.parent.mkdir()
            verify.LAB.parent.chmod(0o775)
            with self.assertRaises(ValueError):
                verify.private_directory()
            self.assertFalse(verify.LAB.exists())

    def test_rejects_public_storage_and_links(self):
        with tempfile.TemporaryDirectory() as root, patch.object(verify, "LAB", Path(root) / "private"):
            verify.LAB.mkdir()
            verify.LAB.chmod(0o755)
            with self.assertRaises(ValueError):
                verify.private_directory()
            verify.LAB.rmdir()
            verify.LAB.symlink_to(root)
            with self.assertRaises(ValueError):
                verify.private_directory()

    def test_failed_proof_cannot_leave_a_verified_record(self):
        with (
            tempfile.TemporaryDirectory() as root,
            patch.object(verify, "LAB", Path(root) / "private"),
            patch.object(cases, "inputs", return_value=samples()),
            patch.object(verify, "probe"),
            patch.object(verify, "prove", side_effect=[None, ValueError]),
        ):
            output = verify.private_directory()
            with self.assertRaises(ValueError):
                verify.run(output, inputs_only=False)
            self.assertFalse((output / "verified.json").exists())
            manifest = json.loads((output / "inputs.json").read_text())
            mapping = json.loads((output / "mapping.json").read_text())
            self.assertEqual(set(mapping), set(manifest["reviews"]))
            self.assertCountEqual(mapping.values(), [True, False])
            self.assertNotIn("mapping", manifest)

    def test_only_one_exact_test_with_the_expected_result_counts(self):
        for passed, status, code, totals in (
            (True, "ok", 0, "1 passed; 0 failed"),
            (False, "FAILED", 101, "0 passed; 1 failed"),
        ):
            line = f"test {verify.TEST} ... {status}\n"
            output = f"running 1 test\n{line}condition\ntest result: {status}. {totals}; 0 ignored\n"
            verify.check(subprocess.CompletedProcess([], code, output), "condition", should_pass=passed)
            for rc, stdout in (
                (101, "build failed"), (0, "running 0 tests"), (1, output),
                (code, output.replace("running 1 test", "running 0 tests")),
                (code, output.replace(verify.TEST, "other")), (code, line + output),
                (code, output.replace(totals, "0 passed; 0 failed")),
            ):
                with self.assertRaises(ValueError):
                    verify.check(subprocess.CompletedProcess([], rc, stdout), "condition", should_pass=passed)
            if not passed:
                with self.assertRaises(ValueError):
                    verify.check(subprocess.CompletedProcess([], code, output), "other", should_pass=False)
