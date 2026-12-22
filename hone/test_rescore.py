import errno
from hashlib import sha256
from itertools import product
import os
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from inspect_ai import Task
from inspect_ai.log import read_eval_log
from inspect_ai.scorer import CORRECT, INCORRECT
import pyseccomp

import isolate
import offline
import rescore


class ScriptedReview(unittest.TestCase):
    def test_inspect_regrades_frozen_answers_without_a_reviewer(self):
        runs = rescore.HERE.parent / ".lab/hone/runs"
        invoke = rescore.invoke
        answers = {}

        def record(run, sample_id, *inputs):
            output = invoke(run, sample_id, *inputs)
            answers[sample_id] = output
            return output

        with patch.object(rescore, "invoke", side_effect=record) as calls:
            run = rescore.execute(runs)
            self.assertEqual(calls.call_count, 5)
            original, = (run / "execution").glob("*.eval")
            digest = sha256(original.read_bytes()).hexdigest()
            first = read_eval_log(original)
            saved = rescore.rescore(run)
            self.assertEqual(calls.call_count, 5)
        self.assertEqual(sha256(original.read_bytes()).hexdigest(), digest)
        self.assertEqual(saved.eval.metadata["original_sha256"], digest)
        self.assertEqual(saved.eval.eval_id, first.eval.eval_id)
        self.assertEqual([s.name for s in first.eval.scorers], ["behavior_v1"])
        self.assertEqual([s.name for s in saved.eval.scorers], ["behavior_v1", "location_v2"])
        for log in (first, saved):
            self.assertTrue(answers == {s.id: s.output.completion.encode() for s in log.samples})
        earlier = {s.id: s.scores["behavior_v1"] for s in first.samples}
        self.assertTrue(earlier == {s.id: s.scores["behavior_v1"] for s in saved.samples})
        self.assertEqual((run / "invocations").read_text().splitlines(), list("abcde"))
        self.assertTrue(all(p.stat().st_mode & 0o077 == 0 for p in [run, *run.rglob("*")]))
        grades = {s.id: tuple((s.scores[name].value, s.scores[name].explanation)
                              for name in ("behavior_v1", "location_v2")) for s in saved.samples}
        hit = (CORRECT, "hit")
        miss = (INCORRECT, "missed finding")
        clean = (CORRECT, "clean control")
        unsupported = (INCORRECT, "unsupported claim")
        self.assertEqual(grades, {
            "a": (hit, hit),
            "b": (miss, miss),
            "c": (clean, clean),
            "d": (unsupported, unsupported),
            "e": (hit, (INCORRECT, "missing or inaccurate location")),
        })
        with self.assertRaises(FileExistsError):
            rescore.rescore(run)
        first.samples[0].metadata["answer_sha256"] = "invalid"
        with self.assertRaises(ValueError):
            rescore.evidence(first)

    def test_only_the_right_file_and_line_can_satisfy_the_second_grader(self):
        finding = "An empty list of tabs returns -1. It should return 0."
        for file, line in product(("tabs.py", "other.py", "dir/tabs.py"), ("2", "1", "20", "02", "")):
            with self.subTest(file=file, line=line):
                answer = f"{file}:{line}\n{finding}\n"
                self.assertEqual(rescore.verdict(answer, "subtract", False).value, CORRECT)
                expected = CORRECT if (file, line) == ("tabs.py", "2") else INCORRECT
                self.assertEqual(rescore.verdict(answer, "subtract", True).value, expected)
                for strict in (False, True):
                    self.assertEqual(rescore.verdict(answer, "count", strict).value, INCORRECT)
                    self.assertEqual(rescore.verdict(answer + "More\n", "subtract", strict).value, INCORRECT)

    def test_a_failed_review_stops_the_evaluation(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            runs = root / "runs"
            runs.mkdir()
            for name in ("experiment.toml", "isolate.py"):
                (root / name).write_bytes((rescore.HERE / name).read_bytes())
            (root / "reviewer.py").write_text("raise SystemExit(1)\n")
            with patch.object(rescore, "HERE", root), self.assertRaisesRegex(RuntimeError, "Scripted evaluation failed"):
                rescore.execute(runs)
            run, = runs.iterdir()
            self.assertEqual((run / "invocations").read_text().splitlines(), ["a"])
            with self.assertRaises(ValueError):
                rescore.rescore(run)
            self.assertFalse((run / "location_v2.eval").exists())

    def test_private_directories_reject_access_by_others(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            for mode in (0o700, 0o755):
                runs = offline.private_runs(root)
                self.assertEqual(runs, root / ".lab/hone/runs")
                (root / ".lab").chmod(mode)
                for path in (runs.parent, runs):
                    path.chmod(0o755)
                    with self.assertRaises(PermissionError):
                        offline.private_runs(root)
                    path.chmod(0o700)
            runs.rmdir()
            runs.symlink_to(root)
            with self.assertRaises(PermissionError):
                offline.private_runs(root)

    def test_failed_checks_report_only_the_method_name(self):
        class Example(unittest.TestCase):
            def test_problem(self):
                with self.subTest(detail="private data"):
                    self.fail("private reason")

        result = unittest.TestResult()
        Example("test_problem").run(result)
        with patch.object(unittest, "main") as main:
            main.return_value.result = result
            with self.assertRaises(offline.VerificationFailed) as caught:
                offline.verify(None, True)
        self.assertEqual(str(caught.exception), "test_problem")

    def test_only_a_verified_rescore_is_published(self):
        with TemporaryDirectory() as folder:
            run = rescore.execute(Path(folder))
            result = run / "location_v2.eval"
            write = rescore.write_eval_log

            def incomplete(log, path):
                log.samples[0].scores.pop("location_v2")
                write(log, path)

            with patch.object(rescore, "write_eval_log", side_effect=incomplete), self.assertRaises(ValueError):
                rescore.rescore(run)
            self.assertFalse(result.exists())
            with patch.object(rescore, "invoke") as calls:
                rescore.rescore(run)
                calls.assert_not_called()
            self.assertTrue(result.is_file())

    def test_missing_output_is_never_a_miss_or_a_clean_control(self):
        for case, strict, empty in product(rescore.SOURCES, (False, True), ("", " \n")):
            with self.assertRaises(ValueError):
                rescore.verdict(empty, case, strict)

    def test_definition_selects_samples_without_launching_anything(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            definition = root / "experiment.toml"
            plan = 'version = 1\nbrief = "Check the count"\n'
            trial = '[[trial]]\nid = "one"\ncase = "count"\nreply = "none"\n'
            definition.write_text(plan + trial)
            task = rescore.experiment(root)
            self.assertIsInstance(task, Task)
            self.assertEqual(task.version, 1)
            self.assertEqual([(s.id, s.input) for s in task.dataset], [("one", "Check the count")])
            for invalid in (plan, plan + "trial = 1", plan + trial * 2, plan.replace("1", "true") + trial,
                            plan + trial + 'model = "other"', plan + trial.replace("count", "other"),
                            plan + trial.replace("none", "other")):
                definition.write_text(invalid)
                with self.assertRaises(ValueError):
                    rescore.experiment(root)
            self.assertFalse((root / "invocations").exists())

    def test_the_coordinator_cannot_open_a_network_socket(self):
        with self.assertRaises(PermissionError):
            socket.socket()

    def test_the_reviewers_own_file_opens_are_denied(self):
        with TemporaryDirectory() as folder:
            run = Path(folder)
            (run / "execution").mkdir()
            grade = run / "execution/grades.eval"
            marker = run / "evaluator-marker"
            grade.touch()
            marker.write_text("evaluator only")
            (run / "isolate.py").write_bytes((rescore.HERE / "isolate.py").read_bytes())
            (run / "reviewer.py").write_text(
                "import os, sys\n"
                "try:\n"
                "    os.open(sys.argv[1], int(sys.argv[2]))\n"
                "except PermissionError as error:\n"
                "    print(error.errno)\n"
            )
            with patch.object(rescore, "HERE", run):
                for path, access in ((marker, os.O_RDONLY), ("tabs.py", os.O_WRONLY),
                                     (grade, os.O_RDONLY), (grade, os.O_WRONLY)):
                    result = rescore.invoke(run, "probe", str(path), rescore.SOURCES["count"], str(access))
                    self.assertEqual(int(result), errno.EPERM)

    def test_failure_to_install_the_reviewer_filter_stops_before_the_probes(self):
        with (patch.object(pyseccomp.SyscallFilter, "load", side_effect=PermissionError),
              patch.object(isolate, "require_denied") as probe):
            with self.assertRaises(PermissionError):
                isolate.restrict("marker", "grade")
            probe.assert_not_called()

    def test_a_successful_access_or_a_missing_marker_fails_the_probe(self):
        with self.assertRaises(RuntimeError):
            isolate.require_denied(os.stat, ".")
        with self.assertRaises(FileNotFoundError):
            isolate.require_denied(os.stat, "absent-marker")

    def test_a_failed_process_cannot_supply_an_answer(self):
        with TemporaryDirectory() as folder:
            run = Path(folder)
            (run / "execution").mkdir()
            (run / "execution/grades.eval").touch()
            with self.assertRaises(ValueError):
                rescore.invoke(run, "test", "review", rescore.SOURCES["count"], "none")
            self.assertFalse((run / "invocations").exists())
            (run / "evaluator-marker").touch()
            with patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(1, "reviewer")) as process:
                with self.assertRaises(subprocess.CalledProcessError):
                    rescore.invoke(run, "test", "review", rescore.SOURCES["count"], "none")
                self.assertEqual(process.call_count, 1)
