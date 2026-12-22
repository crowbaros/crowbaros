import itertools
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import cases, probe, verify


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

    def test_untracked_file_is_an_exposure(self):
        (self.repo / "notes").write_text("extra")
        with self.assertRaises(ValueError):
            cases.check_project(self.repo, self.review)

    def test_missing_isolation_never_falls_back_to_host_execution(self):
        marker = self.root / "marker"
        marker.touch()
        with patch.object(verify, "isolated", side_effect=FileNotFoundError) as start:
            with self.assertRaises(FileNotFoundError):
                verify.probe(self.repo, self.review, marker)
            start.assert_called_once()

    def test_readable_marker_or_writable_file_fails_the_probe(self):
        for mode in ("rb", "r+b"):
            with self.assertRaises(RuntimeError):
                probe.denied(self.repo / "AGENTS.md", mode, 2)


class ObservationTests(unittest.TestCase):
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
                (code, output.replace(verify.TEST, "other")), (code, line + output),
                (code, output.replace(totals, "0 passed; 0 failed")),
            ):
                with self.assertRaises(ValueError):
                    verify.check(subprocess.CompletedProcess([], rc, stdout), "condition", should_pass=passed)
            if not passed:
                with self.assertRaises(ValueError):
                    verify.check(subprocess.CompletedProcess([], code, output), "other", should_pass=False)
