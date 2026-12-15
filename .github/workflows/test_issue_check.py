import json
import subprocess
import unittest
from unittest.mock import patch

import issue_check


def issue(*assignees, state="open", body=""):
    return {"state": state, "assignees": [{"login": name} for name in assignees], "body": body}


def pull(title="A change", body=None):
    return {"number": 38, "title": title, "body": body}


class IssueCheck(unittest.TestCase):
    def check(self, record, *, pulls=None, blockers=None, fallback=None, frontier=False):
        replies = {
            "issues/12": record,
            "pulls?state=open&per_page=100": pulls or [[]],
            "issues/12/dependencies/blocked_by?per_page=100": blockers or [[]],
        }
        replies.update(fallback or {})

        def read(command, **options):
            prefix = ["gh", "api", "--method", "GET", "--hostname", "github.com"]
            self.assertEqual(command[:6], prefix)
            path = command[-1].removeprefix("repos/crowbaros/crowbaros/")
            value = replies[path]
            self.assertEqual(command[6:-1], ["--paginate", "--slurp"] if isinstance(value, list) else [])
            return json.dumps(value)

        with patch.object(subprocess, "check_output", side_effect=read):
            return issue_check.reason(12, "driver", frontier)

    def test_only_open_issues_held_by_nobody_else_are_available(self):
        for record in (issue(), issue("Driver")):
            self.assertIsNone(self.check(record))
        for record in (issue("someone"), issue("driver", "someone"), issue(state="closed"),
                       dict(issue(), pull_request={})):
            self.assertTrue(self.check(record))

    def test_any_page_of_open_pulls_can_name_the_issue(self):
        for match in (pull("Fix #12"), pull(body="Closes crowbaros/crowbaros#12."),
                      pull(body="See https://github.com/CrowbarOS/CrowbarOS/issues/12#issuecomment-3"),
                      pull(body="See GH-12")):
            self.assertIn("#38", self.check(issue(), pulls=[[pull()], [match]]))
        others = [pull("#123"), pull("other/crowbaros#12"), pull(body="https://github.com/o/r/issues/12")]
        self.assertIsNone(self.check(issue(), pulls=[others]))

    def test_frontier_uses_all_dependency_pages_and_only_open_blockers(self):
        closed = {"number": 5, "state": "closed"}
        active = {"number": 11, "state": "open"}
        self.assertIn("#11", self.check(issue("driver"), blockers=[[closed], [active]], frontier=True))
        self.assertIsNone(self.check(issue("driver"), blockers=[[closed]], frontier=True))
        self.assertIsNone(self.check(issue(), blockers=[[active]]))

    def test_frontier_also_reads_fallback_dependencies(self):
        fallback = {"issues/5": issue(state="closed"), "issues/6": issue()}
        record = issue(body="Part of #8\nBlocked by: #5, #6\nSee #7")
        self.assertIn("#6", self.check(record, frontier=True, fallback=fallback))
        fallback["issues/6"] = issue(state="closed")
        self.assertIsNone(self.check(record, frontier=True, fallback=fallback))
        self.assertTrue(self.check(issue(body="Blocked by: unclear"), frontier=True))

    def test_missing_pages_cannot_report_a_free_issue(self):
        with self.assertRaises(ValueError):
            self.check(issue(), pulls=[{}])

    def test_api_failure_cannot_report_a_free_issue(self):
        with patch("sys.stderr"), patch.object(subprocess, "check_output", side_effect=subprocess.CalledProcessError(1, ["gh"])):
            self.assertEqual(issue_check.main(["12", "driver"]), 2)

    def test_a_number_cannot_change_the_api_path(self):
        with patch("sys.stderr"), self.assertRaises(SystemExit), patch.object(subprocess, "check_output") as request:
            issue_check.main(["../other", "driver"])
        request.assert_not_called()
