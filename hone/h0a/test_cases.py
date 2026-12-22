import errno
import itertools
import json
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


class ObservationTests(unittest.TestCase):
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
